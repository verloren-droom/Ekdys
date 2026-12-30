#!/usr/bin/env python3
"""Run the local administrator and two-subject chat acceptance fixtures."""
import argparse
import fcntl
from contextlib import ExitStack, contextmanager
from datetime import UTC, datetime, timedelta
import ipaddress
import json
import math
import os
from pathlib import Path
import re
import resource
import secrets
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import time

from scripts import ROOT
from scripts.ekdys_tools.processes import cleanup_process_group, run_process_group
from scripts.ekdys_tools.server_fixture import RFC1918_NETWORKS, default_lan_address

import server as chat
from registration import check_profile, control, probe

WINDOW_SECONDS = 1800
SETUP_SECONDS = 120
RENEW_SECONDS = 600
READY_SECONDS = 30
ADMIN_FIXTURE = "publication::packages::management::manual"


@contextmanager
def acceptance_instance():
    """Hold one interactive acceptance deployment per local user across output directories."""
    directory = Path("/tmp") / f"ekdys-acceptance-{os.getuid()}"
    directory.mkdir(mode=0o700, exist_ok=True)
    fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        info = os.fstat(fd)
        if info.st_uid != os.getuid() or stat.S_IMODE(info.st_mode) != 0o700:
            raise RuntimeError("invalid_acceptance_lock_directory")
        lock = os.open("instance.lock", os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600, dir_fd=fd)
        try:
            info = os.fstat(lock)
            if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or stat.S_IMODE(info.st_mode) != 0o600:
                raise RuntimeError("invalid_acceptance_lock")
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                raise RuntimeError("acceptance_already_running") from None
            yield
        finally:
            os.close(lock)
    finally:
        os.close(fd)


def publish(path, value):
    temporary = path.with_suffix(".new")
    with temporary.open("x", encoding="utf-8") as output:
        json.dump(value, output, ensure_ascii=False, indent=2)
        output.write("\n")
    temporary.replace(path)


PUBLIC_ACCOUNT_FIELDS = (
    "id", "origin", "address", "certificate", "roots", "crls", "crl_sha256",
    "account_authority", "account_deployment",
)


def valid_sources(local, additional):
    network = next((net for net in RFC1918_NETWORKS if local in net), None)
    if additional is None:
        return network is not None
    return network is not None and additional != local and additional in network


def publish_connection(destination, account):
    public = {key: account[key] for key in PUBLIC_ACCOUNT_FIELDS}
    publish(destination, {"formatVersion": 1, "account": public})


def service_connection(discovered, name):
    """Apply just the CLI-selected route, retaining its exact connection binding."""
    route = discovered["services"][name]
    permitted = {
        "registration": {"registration_port", "registration_authority"},
        "administrator": {"origin", "account_role", "account_authority"},
    }
    if set(route["fields"]) != permitted[name]:
        raise RuntimeError("fixture_service_fields_invalid")
    profile = {**json.loads(discovered["profile"]), **route["fields"]}
    return {"profile": json.dumps(profile), "connectionSha256": route["connectionSha256"]}


def verify_login(socket_path, destination, cli, native_probe, *, recovery=False, managed=False):
    shared = destination / "server-login.json"
    source = destination / ("chat-login.json" if managed else "account-profile.json")
    account = json.loads(source.read_text(encoding="utf-8"))
    publish_connection(shared, account)
    discovered = check_profile(shared, cli, discover=True)
    ordinary_command = b"1" if managed else b"u"
    for mode, command in (("administrator", b"c"), ("ordinary", ordinary_command)):
        connection = service_connection(discovered, "administrator" if mode == "administrator" else "registration")
        account = control(socket_path, command)
        request = {**connection, "user": account["mailbox"], "password": account["password"]}
        if mode == "administrator":
            request["action"] = "status"
        if recovery:
            probe(native_probe, cli, f"{mode}-recovery", request, f"{mode}-recovery-verified")
        else:
            probe(native_probe, cli, mode, request, f"{mode}-authenticated")
            if mode == "administrator":
                ordinary = control(socket_path, ordinary_command)
                probe(native_probe, cli, "administrator-rejected", {
                    **connection, "user": ordinary["mailbox"], "password": ordinary["password"],
                    "action": "status",
                }, "administrator-rejected")


def stop_admin(child, socket_path):
    try:
        if child.poll() not in (None, 0):
            raise fixture_error(child, "administrator_fixture_exited")
        if socket_path.exists() and child.poll() is None:
            try:
                receipt = control(socket_path, b"q", timeout=2)
            except (ConnectionError, ValueError):
                receipt = None
            if child.wait(timeout=8) != 0:
                raise fixture_error(child, "administrator_fixture_shutdown_failed")
            if receipt != {"state": "stopping"}:
                raise RuntimeError("administrator_fixture_shutdown_rejected")
    finally:
        if cleanup_process_group(child):
            raise RuntimeError("administrator_fixture_descendants_outlived_owner")


def fixture_error(child, message):
    return fixture_report(message, *child.communicate())


def fixture_report(message, stdout, stderr):
    # Only static locations and bounded error codes can leave the private test process.
    data = stdout + stderr
    locations = re.findall(rb"panicked at ([a-zA-Z0-9_./-]+:[0-9]+:[0-9]+)", data)
    codes = re.findall(rb'Err.*?value: "([a-z_]{3,60})"', data)
    codes += re.findall(rb"(?:ordinary login|registration|management) fixture: ([a-z_]{3,80})", data)
    stages = re.findall(
        rb'\b((?:friend-request|friend-accept|participant-send|participant-receive|'
        rb'chat-overlap|group-create|group-join) failed at [a-z-]{1,32}: [a-z_]{1,60})', data,
    )
    termination = re.findall(rb"(management_(?:request|listener|child)) fixture: ([a-z_]{3,80})", data)
    details = [s.decode("ascii") for s in (locations + codes + stages)[:8]]
    details.extend(f"{stage.decode()}: {cause.decode()}" for stage, cause in termination[:3])
    return RuntimeError(" ".join([message, *details]))


def wait_ready(child, path):
    deadline = time.monotonic() + READY_SECONDS
    while True:
        if child.poll() is not None or time.monotonic() >= deadline:
            message = "administrator_fixture_not_ready"
            if child.poll() is not None:
                raise fixture_error(child, message)
            raise RuntimeError(message)
        try:
            return json.loads(path.read_text(encoding="utf-8"))
        except (FileNotFoundError, json.JSONDecodeError):
            # The fixture writes a small public receipt in one file creation.
            time.sleep(0.05)


def admin_environment(directory, cli, worker, package, address, seconds, mailbox):
    return {
        **os.environ,
        "TMPDIR": str(directory.parent),
        "EKDYS_TEST_LOCAL_ADDRESS": address,
        "EKDYS_TEST_CLI": str(cli),
        "EKDYS_TEST_ADMIN_SOCKET": str(directory / "control.sock"),
        "EKDYS_TEST_ADMIN_SECONDS": str(seconds),
        "EKDYS_TEST_ADMIN_MAILBOX": mailbox,
        "EKDYS_STORAGE_TEST_WORKER": str(worker),
        "EKDYS_TEST_CHAT_SERVER": str(package),
    }


def verify_management_budget(directory, startup, cli, worker, package, address, seconds, mailbox):
    directory.mkdir(mode=0o700)
    test = f"{ADMIN_FIXTURE}::administrator_actions_share_one_retry_deadline"
    (stdout, stderr), status, outlived = run_process_group(
        [startup, "--ignored", "--exact", test],
        lambda child: child.communicate(timeout=seconds + READY_SECONDS),
        env=admin_environment(directory, cli, worker, package, address, seconds, mailbox),
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    )
    if outlived:
        raise RuntimeError("administrator_fixture_descendants_outlived_owner")
    if status or b"test result: ok. 1 passed" not in stdout:
        raise fixture_report("administrator_budget_failed", stdout, stderr)


@contextmanager
def administrator(directory, startup, cli, worker, package, address, seconds, *,
                  mailbox, chat_probe=None, chat_source=None, smtp=None):
    socket_path = directory / "control.sock"
    env = admin_environment(directory, cli, worker, package, address, seconds, mailbox)
    if chat_probe:
        env["EKDYS_TEST_CHAT_CLIENT"] = str(package.with_name("client"))
        env["EKDYS_TEST_ACCOUNT_GUI_PROBE"] = str(chat_probe)
    if chat_source:
        env["EKDYS_TEST_ADDITIONAL_CHAT_SOURCE"] = str(chat_source)
    if smtp:
        env["EKDYS_TEST_SMTP_ENDPOINT"] = str(smtp[0])
        env["EKDYS_TEST_SMTP_ROOTS"] = str(smtp[1])
    child = subprocess.Popen(
        [startup, "--ignored", "--exact", f"{ADMIN_FIXTURE}::temporary_administrator"],
        env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        start_new_session=True,
    )
    try:
        yield socket_path, wait_ready(child, directory / "ready.json"), child
    except BaseException:
        # The main loop already consumed the direct child's failure report.
        if child.poll() is not None:
            if cleanup_process_group(child):
                raise RuntimeError("administrator_fixture_descendants_outlived_owner")
        else:
            stop_admin(child, socket_path)
        raise
    else:
        if child.poll() is None or socket_path.exists():
            stop_admin(child, socket_path)
        elif cleanup_process_group(child):
            raise RuntimeError("administrator_fixture_descendants_outlived_owner")
    finally:
        child.stdout.close()
        child.stderr.close()


def serve(destination, bins, cli, startup, native_probe, node, *,
          preflight, local_address, chat_source, mailbox, smtp, stop_at=None, diagnostics=False):
    os.umask(0o077)
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    seconds = 3 if preflight else WINDOW_SECONDS
    admin_seconds = 115 if preflight else WINDOW_SECONDS + SETUP_SECONDS
    if stop_at is not None:
        # Keep the existing maximum management lifetime. Setup consumes part of
        # the remaining time when extending a previously started acceptance run.
        remaining = (stop_at - datetime.now(UTC)).total_seconds()
        if not 0 < remaining <= 3600:
            raise ValueError("invalid_acceptance_cutoff")
        admin_seconds = min(3600, max(120, math.ceil(remaining) + SETUP_SECONDS))
    destination.mkdir(mode=0o700)
    status = destination / "status.json"
    state = {"state": "starting"}
    publish(status, state)

    def terminate(_signal, _frame):
        raise KeyboardInterrupt

    signal.signal(signal.SIGTERM, terminate)
    try:
        with ExitStack() as stack:
            temporary = Path(stack.enter_context(
                tempfile.TemporaryDirectory(prefix="ekdys-chat-", dir="/tmp")
            )).resolve()
            chat_dir = temporary / "chat"
            admin_dir = temporary / "admin"
            chat_dir.mkdir()
            admin_dir.mkdir()
            server, worker = (bins / name for name in ("ekdys-server", "ekdys-worker"))
            package = ROOT / "plugins" / "chat-ts" / "dist" / "server"
            if preflight:
                verify_management_budget(
                    temporary / "budget", startup, cli, worker, package, local_address,
                    admin_seconds, mailbox,
                )
                # Recovery uses an independent supervisor. Finish it before starting
                # the timed fixture so its setup cannot consume the acceptance window.
                recovery_dir = temporary / "recovery"
                recovery_dir.mkdir()
                with administrator(
                    recovery_dir, startup, cli, worker, package, local_address, 120, mailbox=mailbox,
                ) as (endpoint, _, recovery_child):
                    verify_login(endpoint, recovery_dir, cli, native_probe, recovery=True)
                    admin_claim = check_profile(recovery_dir / "server-profile.json", cli)
                    ordinary_claim = check_profile(recovery_dir / "account-profile.json", cli)
                    admin_account = control(endpoint, b"c")
                    ordinary_account = control(endpoint, b"u")
                    probe(native_probe, cli, "maintenance", {
                        **admin_claim, "user": admin_account["id"], "password": admin_account["password"],
                        "ordinary": {**ordinary_claim, "user": ordinary_account["mailbox"], "password": ordinary_account["password"]},
                    }, "maintenance-verified")
            service = None
            if preflight or diagnostics:
                material = chat.prepare(chat_dir, server, worker, package)
                service = chat.start(chat_dir, server, worker, package, *material, create=True)
                stack.callback(service.shutdown)
                chat_profile = destination / "chat-health.json"
                chat.publish_profile(chat_dir, service, chat_profile)
                check_profile(chat_profile, cli)
                if preflight:
                    if chat.moderation(service, {"operation": "word_add", "value": "SPAM"}) != {"status": "updated"}:
                        raise RuntimeError("chat_fixture_moderation_failed")
                chat.client(node, "preflight" if preflight else "ready", service, chat_dir)
                if preflight:
                    chat.renew_permissions(service)

            admin_socket, ready, admin = stack.enter_context(administrator(
                admin_dir, startup, cli, worker, package, local_address,
                admin_seconds, mailbox=mailbox,
                chat_probe=native_probe, chat_source=chat_source, smtp=smtp,
            ))
            reported_at = time.monotonic()
            # The accepted pair sent and received through this same managed service.
            chat_profile_path = admin_dir / "chat-login.json"
            def update_chat_profile():
                # Read identity and contents from the same open file across atomic replacements.
                with chat_profile_path.open(encoding="utf-8") as source:
                    inode = os.fstat(source.fileno()).st_ino
                    profile = json.load(source)
                return inode, profile

            chat_inode, account = update_chat_profile()
            if preflight:
                # Seeding uses the normal login allowance. Wait out its
                # existing window before the extra login and password change.
                time.sleep(61)
                selected = admin_dir / "rotation-profile.json"
                publish(selected, account)
                connection = check_profile(selected, cli)
                ordinary = control(admin_socket, b"1")
                probe(native_probe, cli, "renew-after-password-change",
                      {**connection, "user": ordinary["id"], "password": ordinary["password"]},
                      "ordinary-directory-revised")
                management = check_profile(admin_dir / "server-profile.json", cli)
                administrator_account = control(admin_socket, b"c")
                discovery = admin_dir / "sender-discovery.json"
                publish_connection(discovery, account)
                def mail_configured():
                    return check_profile(discovery, cli, discover=True)["services"]["registration"]["mailConfigured"]

                if mail_configured() is not False:
                    raise RuntimeError("registration_mail_configuration_not_initially_empty")
                auth = {**management, "user": administrator_account["mailbox"],
                        "password": administrator_account["password"]}
                if smtp is None:
                    probe(native_probe, cli, "administrator-mail-sender", auth, "administrator-mail-sender-verified")
                    if mail_configured() is not False:
                        raise RuntimeError("unverified_sender_was_saved")
                registration_profile = check_profile(discovery, cli, discover=True)
                registration_route = registration_profile["services"]["registration"]
                if registration_route["approvalRequired"] is not True:
                    raise RuntimeError("registration_approval_policy_not_discovered")
                claim = {**service_connection(registration_profile, "registration"),
                         "mailbox": "approval-journey@example.test",
                         "proof": secrets.token_hex(32), "recover": False}
                probe(native_probe, cli, "registration", {**claim, "query": False, "apply": True}, "pending-approval")
                probe(native_probe, cli, "administrator-approve-registration", auth, "administrator-approved-registration")
                probe(native_probe, cli, "registration", {**claim, "query": True}, "approved")
                probe(native_probe, cli, "registration", {**claim, "query": False, "apply": True}, "approved")
                probe(native_probe, cli, "administrator", {**auth, "action": "status"}, "administrator-authenticated")
                if control(admin_socket, b"r", timeout=30) != {"state": "restarted"}:
                    raise RuntimeError("supervised_chat_restart_failed")
                renewed_inode, renewed = update_chat_profile()
                if renewed_inode == chat_inode or renewed["account_authority"] == account["account_authority"]:
                    raise RuntimeError("supervised_chat_profile_not_renewed")
                chat_inode, account = renewed_inode, renewed
            # The seeded chat journey can consume the managed directory's
            # rolling login allowance. Let it refill before exposing the run.
            if not preflight:
                time.sleep(61)
            verify_login(admin_socket, admin_dir, cli, native_probe, managed=not preflight)
            publish_connection(destination / "server-login.json", account)
            if stop_at is not None:
                seconds = (stop_at - datetime.now(UTC)).total_seconds()
                if seconds <= 0:
                    raise RuntimeError("acceptance_cutoff_elapsed")
            if ready["expiresInSeconds"] - (time.monotonic() - reported_at) <= seconds + 2:
                raise RuntimeError("administrator_fixture_lifetime_short")

            private_socket = temporary / "acceptance.sock"
            listener = stack.enter_context(socket.socket(socket.AF_UNIX, socket.SOCK_STREAM))
            listener.bind(str(private_socket))
            listener.listen(2)
            started = datetime.now(UTC)
            stops = stop_at or started + timedelta(seconds=seconds)
            deadline = time.monotonic() + (stops - started).total_seconds()
            def remaining_time():
                # Some monotonic clocks pause during system sleep. The published
                # cutoff also applies on wake; a backward clock step cannot extend it.
                return min(deadline - time.monotonic(), stops.timestamp() - time.time())

            renewal = time.monotonic() + RENEW_SECONDS
            state = {"state": "running", "started": started.isoformat(timespec="seconds"),
                     "stops": stops.isoformat(timespec="seconds"),
                     "administrator": ready["id"], "administratorOrigin": ready["origin"],
                     "chatOrigin": account["origin"],
                     **({"chatHealthOrigin": service.origin} if service else {}),
                     "connectionRevision": 1, "smtp": "selected" if smtp else "fixture",
                     "socket": str(private_socket)}
            publish(status, state)
            print("acceptance_ready", flush=True)
            while (remaining := remaining_time()) > 0:
                if service and service.process.poll() is not None:
                    raise RuntimeError("chat_health_exited_early")
                if admin.poll() is not None:
                    raise fixture_error(admin, "administrator_fixture_exited_early")
                # The protected account instance changes when the application restarts.
                if chat_profile_path.stat().st_ino != chat_inode:
                    chat_inode, account = update_chat_profile()
                    publish_connection(destination / "server-login.json", account)
                    state["chatOrigin"] = account["origin"]
                    state["connectionRevision"] += 1
                    state["connectionChanged"] = datetime.now(UTC).isoformat(timespec="seconds")
                    publish(status, state)
                    print("acceptance_connection_renewed", flush=True)
                if service and time.monotonic() >= renewal:
                    chat.renew_permissions(service)
                    renewal += RENEW_SECONDS
                listener.settimeout(min(remaining, 0.25))
                try:
                    peer, _ = listener.accept()
                except TimeoutError:
                    continue
                with peer:
                    try:
                        peer.settimeout(min(0.75, remaining))
                        command = peer.recv(1)
                        remaining = remaining_time()
                        if remaining <= 0:
                            break
                        if command in (b"c", b"u", b"1", b"2", b"m"):
                            reply = control(admin_socket, b"1" if command == b"u" else command,
                                            timeout=min(0.75, remaining))
                        elif command == b"h" and service:
                            reply = chat.client_material(service, chat_dir)
                        else:
                            continue
                        if remaining_time() > 0:
                            peer.sendall(json.dumps(reply).encode("utf-8"))
                    except (TimeoutError, BrokenPipeError, ConnectionResetError):
                        pass
    except KeyboardInterrupt:
        publish(status, {"state": "stopped", "reason": "operator", "stops": state.get("stops"),
                         "ended": datetime.now(UTC).isoformat(timespec="seconds")})
        raise
    except Exception as error:
        reason, _, details = str(error).partition(" ")
        if not re.fullmatch(r"[a-z_]+", reason):
            reason = type(error).__name__
        diagnostic = {}
        if reason == "administrator_fixture_exited_early" and re.fullmatch(r"[a-zA-Z0-9_./:, -]{1,512}", details):
            diagnostic["diagnostic"] = details
        public_state = {key: value for key, value in state.items() if key not in ("socket", "node")}
        publish(status, {**public_state, **diagnostic, "state": "failed", "reason": reason,
                         "ended": datetime.now(UTC).isoformat(timespec="seconds")})
        raise
    else:
        publish(status, {"state": "stopped", "reason": "deadline", "stops": state["stops"],
                         "ended": datetime.now(UTC).isoformat(timespec="seconds")})
        print("acceptance_stopped", flush=True)


def operator(destination, action, ordinary, chat_user, node=None):
    if not sys.stdin.isatty() or not sys.stdout.isatty():
        raise SystemExit("请在本机私密终端运行。")
    state = json.loads((destination / "status.json").read_text(encoding="utf-8"))
    if state["state"] != "running" or datetime.now(UTC) >= datetime.fromisoformat(state["stops"]):
        raise SystemExit("本次验收已结束。")
    if action == "inbox":
        message = control(state["socket"], b"m")
        print("尚无测试验证码" if message is None else message["code"])
        return
    if action == "credentials":
        account = control(state["socket"], chat_user.encode("ascii") if chat_user else b"u" if ordinary else b"c")
        role = f"聊天测试账号 {chat_user}" if chat_user else "普通账号" if ordinary else "服务器管理员账号"
        print(f"{role}登录邮箱  {account['mailbox']}")
        print(f"{role}密码  {account['password']}")
        if chat_user:
            print(f"聊天 ID  {account['id']}")
        return
    if "chatHealthOrigin" not in state:
        raise SystemExit("交互诊断终端需要在启动验收时选择 --diagnostics。")
    chat.run_client(executable(node), "interactive", control(state["socket"], b"h"))


def executable(path):
    if path is None:
        raise SystemExit("请提供 Node.js 24。")
    resolved = Path(path).resolve(strict=True)
    if not resolved.is_file() or not os.access(resolved, os.X_OK):
        raise SystemExit(f"不可执行文件：{resolved}")
    return resolved


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    for action in ("preflight", "serve"):
        launch = commands.add_parser(action)
        launch.add_argument("directory", type=Path)
        if action == "serve":
            launch.add_argument("--diagnostics", action="store_true", help="also start the isolated chat terminal fixture")
            launch.add_argument("--stop-at", type=datetime.fromisoformat, metavar="ISO-8601",
                                help="absolute cutoff with time zone, within the next hour")
        launch.add_argument("--local-address", type=ipaddress.IPv4Address,
                            help="override the default LAN address with a selected local IPv4 address")
        launch.add_argument("--chat-source", type=ipaddress.IPv4Address,
                            help="one additional exact RFC 1918 IPv4 for ordinary account, registration and chat")
        launch.add_argument("--administrator-mailbox", default="admin@example.test",
                            help="login mailbox for the temporary administrator")
        launch.add_argument("--smtp-endpoint", type=Path,
                            help="trusted public SMTP endpoint JSON")
        launch.add_argument("--smtp-roots", type=Path,
                            help="independently trusted SMTP CA PEM")
        launch.add_argument("--sqlcipher-prefix", type=Path, help="native SQLCipher installation for local builds")
        launch.add_argument("--bin-dir", type=Path, help="use a prepared service and matching --startup-test")
        launch.add_argument("--startup-test", type=Path)
        launch.add_argument("--account-probe", type=Path, help="use a prepared macOS account probe")
        launch.add_argument("--node", default=shutil.which("node"))
    for action in ("credentials", "chat", "inbox"):
        command = commands.add_parser(action)
        command.add_argument("directory", type=Path)
        if action == "chat":
            command.add_argument("--node", default=shutil.which("node"))
        if action == "credentials":
            group = command.add_mutually_exclusive_group()
            group.add_argument("--ordinary", action="store_true")
            group.add_argument("--chat-user", choices=("1", "2"))
    args = parser.parse_args()
    directory = args.directory.resolve()
    if args.action in ("credentials", "chat", "inbox"):
        operator(directory, args.action, getattr(args, "ordinary", False), getattr(args, "chat_user", None), getattr(args, "node", None))
        return
    stop_at = getattr(args, "stop_at", None)
    if stop_at is not None and (stop_at.utcoffset() is None or
            not 0 < (stop_at - datetime.now(UTC)).total_seconds() <= 3600):
        parser.error("--stop-at requires a future, timezone-aware cutoff within one hour")
    smtp = None
    if (args.smtp_endpoint is None) != (args.smtp_roots is None):
        parser.error("--smtp-endpoint and --smtp-roots must be supplied together")
    if args.smtp_endpoint is not None:
        smtp = (args.smtp_endpoint.resolve(strict=True), args.smtp_roots.resolve(strict=True))
    if (args.bin_dir is None) != (args.startup_test is None):
        parser.error("--bin-dir and --startup-test must be supplied together")
    if args.bin_dir and args.sqlcipher_prefix:
        parser.error("--sqlcipher-prefix is only used when building the service")
    try:
        local_address = args.local_address or default_lan_address()
    except RuntimeError as error:
        parser.error(str(error))
    if not valid_sources(local_address, args.chat_source):
        parser.error("select a private LAN address; an additional client must be distinct and in the same private range")
    from prepare import build_probe, build_service

    node = executable(args.node)
    with ExitStack() as stack:
        if args.action == "serve":
            stack.enter_context(acceptance_instance())
        if args.bin_dir:
            bins, startup = args.bin_dir.resolve(strict=True), args.startup_test
        else:
            bins, startup = build_service(node, args.sqlcipher_prefix, accounts=True)
        for name in ("ekdys-server", "ekdys-worker"):
            executable(bins / name)
        probe_path = args.account_probe
        if probe_path is None:
            temporary = stack.enter_context(tempfile.TemporaryDirectory(prefix="ekdys-account-probe-"))
            probe_path = build_probe(Path(temporary))
        serve(directory, bins, executable(bins / "ekdys-cli"), executable(startup),
              executable(probe_path), node, preflight=args.action == "preflight",
              local_address=str(local_address), chat_source=args.chat_source,
              mailbox=args.administrator_mailbox, smtp=smtp, stop_at=stop_at, diagnostics=getattr(args, "diagnostics", False))


if __name__ == "__main__":
    main()
