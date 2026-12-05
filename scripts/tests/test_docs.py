"""Verify that the documentation scanner checks source directories and reports bad links."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from scripts.checks import docs


class DocumentationTests(unittest.TestCase):
    def test_fence_markers_with_text_do_not_end_fenced_examples(self):
        body = (
            "```markdown\n```python\n# Hidden\n[example](absent.md)\n```` \t\n"
            "   ~~~~markdown\n~~~\n~~~~ trailing text\n```\n# Also hidden\n   ~~~~\n"
            "```invalid`info [visible](absent.md)\n# Visible\n"
        )
        self.assertEqual(list(docs.prose(body)), [
            (12, "```invalid`info [visible](absent.md)"), (13, "# Visible"),
        ])
        self.assertEqual(docs.anchors(body), {"visible"})

    def test_readme_images_badge_destinations_and_inline_examples(self):
        line = ('<IMG alt="logo" SRC="logo.svg"> [![badge](badge.svg)](guide.md#start) '
                '<a href="docs/a&amp;b.md">Guide</a> `<img src="example.svg">`')
        self.assertCountEqual(docs.link_targets(line), ["logo.svg", "badge.svg", "guide.md#start", "docs/a&b.md"])

    def test_duplicate_headings_do_not_reuse_an_explicitly_numbered_anchor(self):
        self.assertEqual(docs.anchors("# A\n# A-1\n# A\n# A-1"), {"a", "a-1", "a-2", "a-1-1"})

    def test_source_build_docs_are_checked_and_generated_builds_are_pruned(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            sources = [root / name / "README.md" for name in ("assets/logos", "crates/sample", "scripts/build", "tools/example")]
            generated = [root / name / "README.md" for name in (
                "apps/example/build", "crates/sample/target", "tools/example/.cache", "sdk/ts/.build",
            )]
            for path in sources + generated:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("[missing](absent.md)\n", encoding="utf-8")
            with patch.object(docs, "REQUIRED", ()):
                files, errors = docs.check(root)
            self.assertCountEqual(files, sources)
            self.assertCountEqual(errors, [
                f"{path.relative_to(root)}:1: missing local target: absent.md" for path in sources
            ])

    def test_malformed_link_reports_its_line_without_stopping_the_scan(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "README.md").write_text(
                "# Heading\n[bad](https://[invalid)\n[missing](absent.md)\n[local](#heading)\n"
                "![](missing-divider.svg)\n",
                encoding="utf-8",
            )
            with patch.object(docs, "REQUIRED", ()):
                _, errors = docs.check(root)
            self.assertEqual(errors, [
                "README.md:2: invalid link: https://[invalid",
                "README.md:3: missing local target: absent.md",
                "README.md:5: missing local target: missing-divider.svg",
            ])
