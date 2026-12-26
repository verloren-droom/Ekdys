"""Compile acceptance probes against the same channel, exchange and session as the Mac client."""
from scripts import ROOT


def account_probe_command(output, *, extra_sources=(), defines=()):
    client = ROOT / "apps/ekdys-client"
    return [
        "swiftc", "-O", *(flag for name in defines for flag in ("-D", name)), "-o", output,
        client / "apple/AccountChannel.swift",
        client / "apple/AccountExchange.swift",
        client / "macos/Runner/BundledCLI.swift",
        client / "macos/Runner/AccountSession.swift",
        ROOT / "tests/platform/account/macos_session.swift",
        *extra_sources,
    ]
