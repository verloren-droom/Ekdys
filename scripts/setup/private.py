#!/usr/bin/env python3
"""Ekdys 本机准备与结果日志：直接运行进入中文向导，私密数据由受信程序读取。"""
import argparse
import json
import os
from pathlib import Path
import signal
import stat
import subprocess
import sys
import tempfile

from scripts import ROOT


BUNDLED = ROOT.is_file()
PROGRAM_DIRECTORY = ROOT.parent if BUNDLED else ROOT / "target/debug"
AVAILABILITY = {
    "authority": ("none", "separate-system", "state-service", "hardware"),
    "mail": ("not-configured", "configured"),
    "target": ("none", "linux-arm64", "linux-x64", "macos-arm64", "windows", "android", "ios"),
    "second_endpoint": ("no", "yes"),
}


class PublicArguments(argparse.ArgumentParser):
    def error(self, message):
        # Do not quote malformed arguments: a misplaced password must not be
        # copied into stderr by argparse. The terminal owner reads all secrets.
        self.exit(2, "private_setup_arguments_invalid：参数不完整或无效。直接运行脚本进入中文向导；秘密只在私密终端提示后输入。\n")


def parser():
    default_location = "配置向导所在目录" if BUNDLED else "工作区 target/debug"
    command = PublicArguments(description=__doc__, epilog=(
        "直接运行向导，按固定顺序逐步输入。"
        "向导只读取公开选择；根、密码、邮箱、SMTP授权码和验证码由原Rust私密终端读取。"
        "只保存去隐私摘要，不保存终端正文或参数，不自动重试。"))
    command.add_argument("--server", type=Path, default=PROGRAM_DIRECTORY / "ekdys-server",
                         help=f"显式选择可信服务端程序；默认从{default_location}加载")
    command.add_argument("--cli", type=Path, default=PROGRAM_DIRECTORY / "ekdys-cli",
                         help=f"显式选择可信 CLI 程序；默认从{default_location}加载")
    command.add_argument("--log", type=Path,
                         help="指定新的摘要文件；默认自动创建并显示日志路径，不覆盖旧文件")
    areas = command.add_subparsers(dest="area")
    inputs = areas.add_parser("inputs", help="固定选项的环境声明；不执行真实验收")
    for name, choices in AVAILABILITY.items():
        inputs.add_argument("--" + name.replace("_", "-"), choices=choices, required=True,
                            help="只声明可用条件，不填地址、身份或凭据")
    mail = areas.add_parser("mail", help="管理员初始化、加密SMTP配置及单封收件测试")
    modes = mail.add_subparsers(dest="mode", required=True)
    setup = modes.add_parser("setup", help="首次创建新的管理员与邮件配置")
    setup.add_argument("directory", help="尚不存在的新部署目录，使用绝对路径")
    setup.add_argument("roots", help="独立可信的公共SMTP CA证书PEM文件")
    for mode in ("configure", "sender", "limits", "finish-initialization", "test"):
        operation = modes.add_parser(mode)
        for name in ("administrator", "deployment", "administrator_hash", "mail", "mail_hash", "roots"):
            operation.add_argument(name, help="公开选择；只有configure的mail_hash可以为new")
    users = areas.add_parser("users", help="本机账号目录初始化、查询、停用及设备撤销等")
    modes = users.add_subparsers(dest="mode", required=True)
    change_email = modes.add_parser("change-email", help="验证本人原密码及新邮箱后换邮箱")
    for name in ("users", "deployment", "users_hash", "mail", "mail_hash", "roots"):
        change_email.add_argument(name)
    for mode in ("initialize", "finish-initialization", "register", "recover", "limits", "inspect", "disable", "revoke-devices", "media-permission", "media-history"):
        operation = modes.add_parser(mode)
        for name in ("administrator", "deployment", "administrator_hash", "users"):
            operation.add_argument(name)
        if mode != "initialize":
            operation.add_argument("users_hash", help="独立保存的当前目录摘要")
        if mode in ("disable", "revoke-devices"):
            operation.add_argument("user_id")
        if mode in ("register", "recover"):
            for name in ("mail", "mail_hash", "roots"):
                operation.add_argument(name)
    client = areas.add_parser("client", help="客户端加密服务器配置与普通账号操作")
    modes = client.add_subparsers(dest="mode", required=True)
    for mode in ("init", "change", "show", "probe", "login-password", "login-device",
                 "register-device", "revoke-device", "rotate-password"):
        operation = modes.add_parser(mode)
        operation.add_argument("record")
        if mode != "init":
            operation.add_argument("profile")
            operation.add_argument("current_hash", help="独立保存的当前配置摘要")
    return command


def selection(args):
    if args.area == "users" and args.mode == "change-email":
        return args.server, ["--users-terminal", "change-email", *[getattr(args, name) for name in
            ("users", "deployment", "users_hash", "mail", "mail_hash", "roots")]]
    if args.area == "mail":
        fields = ("directory", "roots") if args.mode == "setup" else (
            "administrator", "deployment", "administrator_hash", "mail", "mail_hash", "roots")
        return args.server, ["--mail-terminal", args.mode, *[getattr(args, name) for name in fields]]
    if args.area == "users":
        fields = ["administrator", "deployment", "administrator_hash", "users"]
        if args.mode != "initialize":
            fields.append("users_hash")
        if args.mode in ("disable", "revoke-devices"):
            fields.append("user_id")
        if args.mode in ("register", "recover"):
            fields.extend(("mail", "mail_hash", "roots"))
        return args.server, ["--users-terminal", args.mode, *[getattr(args, name) for name in fields]]
    fields = [args.record]
    if args.mode != "init":
        fields.extend((args.profile, args.current_hash))
    return args.cli, ["server", "terminal", args.mode, *fields]


class Summary:
    """An allowlisted diagnostic, never a product transaction receipt."""
    def __init__(self, path, operation):
        self.operation = operation
        self.fd = None
        if path is None and BUNDLED:
            self.fd, name = tempfile.mkstemp(prefix="ekdys-setup-", suffix=".json")
            self.path = Path(name)
        elif path is None:
            directory = ROOT / ".cache/private-setup"
            directory.mkdir(mode=0o700, parents=True, exist_ok=True)
            details = directory.lstat()
            if not stat.S_ISDIR(details.st_mode) or details.st_uid != os.getuid() or details.st_mode & 0o077:
                raise OSError
            self.fd, name = tempfile.mkstemp(prefix="run-", suffix=".json", dir=directory)
            self.path = Path(name)
        else:
            self.path = path.absolute()
            self.fd = os.open(self.path, os.O_RDWR | os.O_CREAT | os.O_EXCL | os.O_CLOEXEC | os.O_NOFOLLOW, 0o600)
        try:
            self.write("not_started")
            directory_fd = os.open(self.path.parent, os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC)
            try:
                os.fsync(directory_fd)
            finally:
                os.close(directory_fd)
        except BaseException:
            os.close(self.fd)
            self.fd = None
            raise

    def write(self, status, exit_code=None):
        self._write(dict(version=1, operation=self.operation, status=status, exitCode=exit_code))

    def declare(self, availability):
        # A separate report schema: declarations must never masquerade as a
        # successful real mail / authority / device qualification.
        if set(availability) != set(AVAILABILITY) or any(
                value not in AVAILABILITY[name] for name, value in availability.items()):
            raise ValueError("invalid availability selection")
        self._write(dict(version=1, operation="inputs.report", status="declared",
                         availability=availability))

    def _write(self, record):
        raw = (json.dumps(record, separators=(",", ":")) + "\n").encode("ascii")
        os.lseek(self.fd, 0, os.SEEK_SET)
        offset = 0
        while offset < len(raw):
            written = os.write(self.fd, raw[offset:])
            if not written:
                raise OSError
            offset += written
        os.ftruncate(self.fd, len(raw))
        os.fsync(self.fd)

    def close(self):
        if self.fd is not None:
            descriptor = self.fd
            self.fd = None
            os.close(descriptor)


def supervise(executable, arguments):
    # Never pipe or parse stdout/stderr; the original Console alone owns /dev/tty.
    # Keep the foreground controlling terminal, with no new session or PTY relay.
    child = subprocess.Popen([str(executable), *arguments], stdin=subprocess.DEVNULL,
                             stdout=subprocess.DEVNULL, close_fds=True)
    previous = {}
    interrupted = False
    def stop(signum, _frame):
        nonlocal interrupted
        interrupted = True
        if child.poll() is None:
            child.send_signal(signum)
    try:
        for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            previous[signum] = signal.signal(signum, stop)
        try:
            code = child.wait(timeout=930)
            return ("interrupted" if interrupted or code < 0 else "succeeded" if code == 0 else "failed"), code
        except subprocess.TimeoutExpired:
            child.terminate()
            try:
                code = child.wait(timeout=2)
            except subprocess.TimeoutExpired:
                child.kill()
                code = child.wait(timeout=2)
            return "timed_out", code
    finally:
        # Observe the direct child even if a handler or wait unexpectedly fails.
        if child.poll() is None:
            child.kill()
            child.wait(timeout=2)
        for signum, handler in previous.items():
            signal.signal(signum, handler)


def perform(args):
    summary = None
    stage = "create_summary"
    try:
        summary = Summary(args.log, "inputs.report" if args.area == "inputs" else args.area + "." + args.mode)
        print("结果日志：" + str(summary.path), file=sys.stderr)
        if args.area == "inputs":
            stage = "write_summary"
            summary.declare({name: getattr(args, name) for name in AVAILABILITY})
            print("环境声明已保存；本次没有验证邮件、设备或独立状态服务。执行后可让协作者读取上述日志。", file=sys.stderr)
            outcome = 0
        else:
            stage = "select_tool"
            executable, arguments = selection(args)
            # Resolve only the explicitly trusted tool, not a PATH executable or a
            # downloaded candidate. Secrets and product transactions stay in Rust.
            executable = executable.resolve(strict=True)
            if not executable.is_file() or not os.access(executable, os.X_OK):
                raise OSError
            summary.write("running")
            stage = "run_tool"
            status, code = supervise(executable, arguments)
            stage = "write_summary"
            summary.write(status, code)
            # Only static, non-secret diagnostics; log location was selected by the
            # operator or can be found under the documented default directory.
            label = {"succeeded": "已完成", "failed": "失败或未完成", "interrupted": "已中断",
                     "timed_out": "已超时"}[status]
            print(f"操作结束：{label}（status={status}，exitCode={code}）。查看上述摘要；脚本不会自动重试。", file=sys.stderr)
            outcome = 0 if status == "succeeded" else 1
    except (OSError, subprocess.SubprocessError) as error:
        # Do not claim a failed log write means a product operation did not run.
        guidance = {
            "create_summary": "无法创建新日志；检查父目录权限，同名日志不会覆盖。",
            "select_tool": "可信程序不存在或不可执行；检查--server/--cli选择或先完成本地构建。",
            "run_tool": "程序执行或回收失败；保留已有记录和日志，先核对结果。",
            "write_summary": "日志结果未确认；保留已有记录，操作可能已经执行。",
        }
        print(f"private_setup_failed stage={stage} errno={getattr(error, 'errno', None)}："
              + guidance[stage] + " 不自动重试。", file=sys.stderr)
        outcome = 1
    finally:
        if summary is not None:
            try:
                summary.close()
            except OSError:
                print("private_setup_summary_close_failed：日志关闭失败；保留记录并先核对结果，不自动重试。", file=sys.stderr)
                outcome = 1

    return outcome


def main():
    command = parser()
    args = command.parse_args()
    if os.name != "posix":
        command.exit(1, "private_setup_platform_unsupported：请使用受支持的Unix系统终端。\n")
    import resource
    from scripts.ekdys_tools.private_setup_guide import GuideError, run as guide
    stage = "disable_core_dumps"
    try:
        resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
        if resource.getrlimit(resource.RLIMIT_CORE) != (0, 0):
            raise OSError
        if args.area is not None:
            return perform(args)
        stage = "public_guide"
        # Each public terminal is closed before yielding to the original Rust
        # owner. A failed operation stops the sequence and is never replayed.
        operations = guide(args, AVAILABILITY)
        try:
            for selected in operations:
                code = perform(selected)
                if code:
                    return code
        finally:
            operations.close()
        print("引导已结束；已保存日志保留，没有自动重试。", file=sys.stderr)
        return 0
    except GuideError as error:
        print(f"{error.code}：{error.message}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("private_setup_interrupted：已中断，保留已有记录和日志，不自动重试。", file=sys.stderr)
        return 130
    except OSError as error:
        message = ("无法禁用进程转储，未读取输入。" if stage == "disable_core_dumps" else
                   "无法使用当前前台终端；请在本机系统终端直接运行。已保存日志保留。")
        print(f"private_setup_failed stage={stage} errno={error.errno}：{message}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
