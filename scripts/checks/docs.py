#!/usr/bin/env python3
"""Check required documents and supported inline Markdown links without dependencies."""
import argparse
from html.parser import HTMLParser
import os
from pathlib import Path
import re
import sys
from urllib.parse import unquote, urlsplit
from scripts import ROOT


REQUIRED = (
    "README.md", "AGENTS.md", "CONTRIBUTING.md", "docs/README.md",
    "apps/ekdys-client/README.md", "apps/ekdys-client/themes/README.md",
    "apps/ekdys-server/README.md",
    "plugins/README.md", "assets/logos/README.md", "tests/README.md", "tests/fixtures/plugins/README.md",
    "scripts/README.md", "docs/development/m1/README.md", "docs/development/m2/README.md",
    "docs/development/workflow.md", "docs/product/requirements.md",
    "docs/architecture/overview.md", "docs/contracts/README.md", "docs/clients/platforms.md",
    "docs/architecture/core-design.md",
    "docs/architecture/feasibility.md", "docs/clients/ios-distribution.md",
    "docs/security/overview.md", "docs/security/permissions.md", "docs/security/cryptography.md",
    "docs/development/technology-policy.md",
    "docs/security/data-protection.md", "docs/security/defense.md",
    "docs/security/sandbox.md", "docs/development/progress.md",
    "docs/security/data-sharing.md",
    "docs/development/verification.md", "docs/development/roadmap.md",
    "docs/decisions/README.md", "docs/decisions/0001-project-boundaries.md",
    "docs/decisions/0002-client-consistency.md",
    "docs/decisions/0003-plugin-first.md", "docs/development/engineering.md", "docs/plugins/system.md",
    "docs/decisions/0004-generic-host.md", "plugins/chat-ts/docs/protocol.md",
    "docs/decisions/0005-data-encryption.md",
    "docs/decisions/0006-rust-runtime.md", "docs/contracts/host/plugin-host.md",
    "docs/development/m1/local-host.md",
    "docs/contracts/host/worker.md", "docs/decisions/0007-worker-process.md",
    "docs/development/m1/worker.md",
    "docs/development/m1/performance.md",
    "docs/contracts/host/widgets.md", "docs/decisions/0008-declarative-widgets.md",
    "docs/contracts/host/media.md", "docs/development/media.md",
    "docs/development/m1/widgets.md",
    "docs/contracts/host/event-sessions.md",
    "docs/contracts/host/events.md",
    "tests/fixtures/plugins/chat-ts/README.md",
    "docs/decisions/0009-event-service.md",
    "docs/development/m1/events.md",
    "docs/templates/change.md", "docs/templates/contract.md",
    "docs/templates/adr.md", "docs/templates/benchmark.md",
    "plugins/remote-control/docs/design.md", "plugins/media-playback/docs/design.md",
    ".github/pull_request_template.md",
    ".github/workflows/docs.yml",
    ".github/workflows/ci.yml", ".github/workflows/delivery.yml", ".github/workflows/server-release.yml",
    ".github/workflows/client.yml", ".github/workflows/plugin-packages.yml",
    "docs/contracts/host/self-update.md", "docs/development/updates.md",
    "docs/development/history/README.md", "sdk/ts/README.md", "sdk/ts/GUIDE.md",
    "plugins/chat-ts/README.md", "plugins/chat-ts/test/integration/README.md",
    "plugins/chat-ts/docs/extensions.md", "plugins/ai-agent/README.md",
    "plugins/ai-agent/docs/harness.md", "vendor/nix/PATCH.md",
)
# Look ahead so a linked image yields both its source and its destination.
LINK = re.compile(r"(?=\[(?:[^\[\]\n]|!\[[^\]\n]*\]\([^)\n]*\))*\]\(([^)\n]*)\))")
CODE_SPAN = re.compile(r"(?<!`)(`+)(?!`).*?(?<!`)\1(?!`)")
FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})(.*)$")
DOCUMENT_DIRECTORIES = (".github", "apps", "assets", "crates", "docs", "plugins", "scripts", "sdk", "tests", "tools")
GENERATED_DIRECTORIES = {
    ".build", ".cache", ".dart_tool", "Pods", "build", "dist", "ephemeral", "node_modules", "target",
}


def prose(text):
    """Ignore fenced examples; this is a repository check, not a full Markdown parser."""
    active = None
    for line_number, line in enumerate(text.splitlines(), 1):
        match = FENCE.match(line)
        if active is not None:
            if match:
                marker, trailing = match.groups()
                if marker[0] == active[0] and len(marker) >= len(active) and not trailing.strip(" \t"):
                    active = None
            continue
        if match:
            marker, info = match.groups()
            if marker[0] == "~" or "`" not in info:
                active = marker
                continue
        yield line_number, line


class HtmlTargets(HTMLParser):
    def __init__(self):
        super().__init__()
        self.targets = []

    def handle_starttag(self, tag, attrs):
        attribute = {"a": "href", "img": "src"}.get(tag)
        for name, value in attrs:
            if name == attribute and value is not None:
                self.targets.append(value)


def link_targets(line):
    """Inline Markdown links, linked badges and single-line HTML images and anchors."""
    line = CODE_SPAN.sub("", line)
    for match in LINK.finditer(line):
        yield match.group(1).strip()
    if re.search(r"<(?:img|a)\s", line, re.IGNORECASE):
        html = HtmlTargets()
        html.feed(line)
        yield from html.targets


def anchors(text):
    result = set()
    suffixes = {}
    for _, line in prose(text):
        match = re.match(r"^#{1,6}\s+(.+?)(?:\s+#+)?\s*$", line)
        if not match:
            continue
        slug = re.sub(r"[^\w\s-]", "", match.group(1).lower())
        slug = re.sub(r"\s", "-", slug)
        candidate = slug
        count = suffixes.get(slug, 0)
        while candidate in result:
            count += 1
            candidate = f"{slug}-{count}"
        suffixes[slug] = count
        result.add(candidate)
    return result


def check(root):
    root = root.resolve()
    errors = []
    for required in REQUIRED:
        if not (root / required).is_file():
            errors.append(f"missing required document: {required}")
    files = sorted(root.glob("*.md"))
    for name in DOCUMENT_DIRECTORIES:
        directory = root / name
        if not directory.is_dir():
            continue
        for parent, subdirectories, names in os.walk(directory, onerror=lambda error: errors.append(str(error))):
            excluded = GENERATED_DIRECTORIES
            if name == "scripts" and Path(parent) == directory:
                excluded = excluded - {"build"}
            subdirectories[:] = sorted(set(subdirectories) - excluded)
            files.extend(Path(parent) / name for name in sorted(names) if name.endswith(".md"))
    # Check the project's patch notes alongside first-party documentation.
    patch_notes = root / "vendor/nix/PATCH.md"
    if patch_notes.is_file():
        files.append(patch_notes)
    heading_cache = {}
    for path in files:
        try:
            body = path.read_text(encoding="utf-8")
        except (OSError, UnicodeError) as error:
            errors.append(f"{path.relative_to(root)}: {error}")
            continue
        for number, line in prose(body):
            for target in link_targets(line):
                if target.startswith("<") and target.endswith(">"):
                    target = target[1:-1]
                label = f"{path.relative_to(root)}:{number}"
                try:
                    parts = urlsplit(target)
                except ValueError:
                    errors.append(f"{label}: invalid link: {target}")
                    continue
                if parts.scheme or parts.netloc:
                    continue
                try:
                    destination = (path.parent / unquote(parts.path) if parts.path else path).resolve()
                except (OSError, RuntimeError, ValueError) as error:
                    errors.append(f"{label}: cannot resolve local link {target}: {error}")
                    continue
                try:
                    destination.relative_to(root)
                except ValueError:
                    errors.append(f"{label}: local link escapes repository: {target}")
                    continue
                if not destination.is_file():
                    errors.append(f"{label}: missing local target: {target}")
                    continue
                if parts.fragment and destination.suffix.lower() == ".md":
                    try:
                        if destination not in heading_cache:
                            text = body if destination == path else destination.read_text(encoding="utf-8")
                            heading_cache[destination] = anchors(text)
                    except (OSError, UnicodeError) as error:
                        errors.append(f"{label}: {error}")
                        continue
                    if unquote(parts.fragment) not in heading_cache[destination]:
                        errors.append(f"{label}: missing heading anchor: {target}")
    return files, errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT)
    args = parser.parse_args()
    files, errors = check(args.root.resolve())
    if errors:
        print("Documentation check failed:", file=sys.stderr)
        for error in errors:
            print(f"- {error}", file=sys.stderr)
        return 1
    print(f"Documentation check passed: {len(files)} Markdown files; required files and supported inline local links are valid.")
    print("Checked inline Markdown links, linked badges, single-line HTML images and anchors, and local Markdown headings.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
