#!/usr/bin/env python3
"""Exercise the native account bridge against the disposable loopback service."""
import argparse
from pathlib import Path
import json
import os
import re
import secrets
import select
import socket
import subprocess
import sys
import time


def control(path, operation, timeout=8):
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as peer:
        peer.settimeout(timeout)
        peer.connect(str(path))
        peer.sendall(operation)
        with peer.makefile("rb") as source:
            return json.loads(source.read(4096))


def check_profile(path, cli, *, discover=False):
    limit = 131072
    with path.open("rb") as source:
        raw = source.read(limit + 1)
    if not 0 < len(raw) <= limit:
        raise RuntimeError("invalid CLI profile size")
    if discover:
        document = json.loads(raw)
        if set(document) != {"formatVersion", "account"} or document["formatVersion"] != 1:
            raise RuntimeError("invalid shared profile")
        raw = json.dumps(document["account"]).encode()
    deadline = time.monotonic() + 20

    def read_exact(source, size):
        result = bytearray()
        while len(result) < size:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not select.select([source], [], [], remaining)[0]:
                raise RuntimeError("CLI profile response timed out")
            block = source.read(size - len(result))
            if not block:
                raise RuntimeError("CLI profile response ended early")
            result.extend(block)
        return result

    def read_frame(source):
        size = int.from_bytes(read_exact(source, 4), "big")
        if not 1 <= size <= 16384:
            raise RuntimeError("invalid CLI profile response")
        return json.loads(read_exact(source, size))

    with subprocess.Popen(
        [cli, "gui"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        bufsize=0,
    ) as child:
        try:
            session = read_frame(child.stdout)["session"]

            def request_profile(sequence, **fields):
                request = json.dumps({
                    "operation": "server_profile", "sequence": sequence,
                    "session": session, "bytes": len(raw), **fields,
                }).encode()
                frame = memoryview(len(request).to_bytes(4, "big") + request + raw)
                while frame:
                    remaining = deadline - time.monotonic()
                    if remaining <= 0 or not select.select([], [child.stdin], [], remaining)[1]:
                        raise RuntimeError("CLI profile request timed out")
                    written = child.stdin.write(frame)
                    if written:
                        frame = frame[written:]
                response = read_frame(child.stdout)
                if response.pop("sequence", None) != sequence or response.get("status") != "server_profile":
                    code = response.get("code")
                    if isinstance(code, str) and re.fullmatch(r"[a-z_]{3,80}", code):
                        raise RuntimeError(f"fixture_profile_rejected {code}")
                    raise RuntimeError("fixture_profile_rejected")
                return response

            os.set_blocking(child.stdin.fileno(), False)
            result = request_profile(1)
            options = {"discoverServices": True} if discover else {}
            verified = request_profile(2, expectedOrigin=result["origin"], **options)
            services = verified.pop("services") if discover else None
            if verified != result:
                raise RuntimeError("CLI returned a different server selection")
            child.stdin.close()
            if child.wait(timeout=max(0, deadline - time.monotonic())) != 0:
                raise RuntimeError("CLI profile process failed")
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()
    selected = {"profile": raw.decode(), "connectionSha256": result["connectionSha256"]}
    if discover:
        selected["services"] = services
    return selected


def probe(executable, cli, mode, claim, expected, verification=None):
    with subprocess.Popen(
        [executable, cli, mode], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL, text=True,
    ) as child:
        try:
            child.stdin.write(json.dumps(claim) + "\n")
            child.stdin.flush()
            if verification:
                def code_prompt(expected_state):
                    if not select.select([child.stdout], [], [], 15)[0]:
                        raise RuntimeError("native registration did not request a verification code")
                    if child.stdout.readline().strip() != expected_state:
                        raise RuntimeError("unexpected verification state")

                code_prompt("verification-required")
                code = verification()
                if len(code) != (16 if mode == "password-reset" else 8):
                    raise RuntimeError("the current request did not issue a matching verification code")
                if mode == "password-reset":
                    wrong = ("B" if code.startswith("A") else "A") + code[1:]
                else:
                    wrong = code[:-1] + ("1" if code.endswith("0") else "0")
                child.stdin.write(wrong + "\n")
                child.stdin.flush()
                code_prompt("verification-retry")
                if verification() != code:
                    raise RuntimeError("registration changed the issued code during retry")
                child.stdin.write(code + "\n")
                child.stdin.flush()
            child.stdin.close()
            code = child.wait(timeout=20)
            if code != 0 or child.stdout.read().strip() != expected:
                raise RuntimeError(f"{mode}: expected {expected} (probe exit {code})")
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()
    print(f"{mode}: {expected}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture", type=Path)
    parser.add_argument("cli", type=Path, nargs="?")
    parser.add_argument("probe", type=Path, nargs="?")
    parser.add_argument("--inbox", action="store_true", help="Show the fixture's latest code in a private terminal")
    parser.add_argument("--password-reset", action="store_true", help="Test recovery on a fresh fixture")
    args = parser.parse_args()
    socket_path = args.fixture / "control.sock"
    if args.inbox:
        if args.cli or args.probe or args.password_reset or not sys.stdout.isatty():
            parser.error("Use the inbox from a private terminal")
        message = control(socket_path, b"m")
        print("尚无测试验证码" if message is None else message["code"])
        return
    if args.cli is None or args.probe is None:
        parser.error("A CLI and native probe are required")
    user = check_profile(args.fixture / "account-profile.json", args.cli)
    if args.password_reset:
        ordinary = control(socket_path, b"u")
        probe(args.probe, args.cli, "password-reset", {
            **user, "mailbox": ordinary["mailbox"], "query": False, "recover": True,
            "proof": secrets.token_hex(32), "previousPassword": ordinary["password"],
        }, "password-reset-and-authenticated", verification=lambda: control(socket_path, b"m")["code"])
        return
    admin = check_profile(args.fixture / "server-profile.json", args.cli)
    for mode, command, configuration in [
        ("administrator", b"c", admin),
        ("ordinary", b"u", user),
    ]:
        credentials = control(socket_path, command)
        request = {**configuration, "user": credentials["id"], "password": credentials["password"]}
        if mode == "administrator":
            request["action"] = "status"
        probe(args.probe, args.cli, mode, request, f"{mode}-authenticated")

    for mailbox, refused in [("unavailable@example.invalid", True), ("acceptance@example.test", False)]:
        claim = {**user, "mailbox": mailbox, "proof": secrets.token_hex(32)}

        def register(expected, *, query=False, verification=None):
            probe(
                args.probe, args.cli, "registration", {**claim, "query": query},
                expected, verification,
            )

        register("pending-approval")
        if not refused:
            register("pending-approval", query=True)
        if control(socket_path, b"m") is not None:
            raise RuntimeError("mail was sent before approval")
        if control(socket_path, b"a").get("approved") is not True:
            raise RuntimeError("approval did not commit")
        if refused:
            register("email-unavailable")
            if control(socket_path, b"m") is not None:
                raise RuntimeError("refused submission unexpectedly captured a code")
        else:
            register("approved", query=True)
            register(
                "registered-and-authenticated",
                verification=lambda: control(socket_path, b"m")["code"],
            )


if __name__ == "__main__":
    main()
