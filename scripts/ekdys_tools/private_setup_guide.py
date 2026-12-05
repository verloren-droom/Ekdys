"""Public choices only; original Rust Console retains every secret input."""
import os
from copy import copy
from pathlib import Path
import select
import time


class GuideError(Exception):
    def __init__(self, code, message):
        self.code, self.message = code, message
        super().__init__(code)


class Guide:
    def __init__(self, deadline):
        self.deadline = deadline

    def __enter__(self):
        self.fd = os.open("/dev/tty", os.O_RDWR | os.O_CLOEXEC | os.O_NOCTTY)
        try:
            if not os.isatty(self.fd) or os.tcgetpgrp(self.fd) != os.getpgrp():
                raise GuideError("private_setup_terminal_required", "请在本机前台系统终端运行脚本。")
        except BaseException:
            os.close(self.fd)
            raise
        return self

    def __exit__(self, *_):
        os.close(self.fd)

    def show(self, text):
        data = text.encode("utf-8")
        while data:
            size = os.write(self.fd, data)
            if size == 0:
                raise OSError
            data = data[size:]

    def line(self, prompt):
        self.show(prompt)
        data = bytearray()
        while not data.endswith(b"\n"):
            remaining = self.deadline - time.monotonic()
            if remaining <= 0:
                raise GuideError("private_setup_guide_timeout", "公开选择向导已超时，未启动操作。")
            if not select.select([self.fd], [], [], min(remaining, 1))[0]:
                continue
            part = os.read(self.fd, 4097 - len(data))
            if not part:
                raise GuideError("private_setup_guide_eof", "输入已结束，未启动操作。")
            data.extend(part)
            if len(data) > 4096 or b"\n" in data[:-1]:
                raise GuideError("private_setup_public_input_invalid", "公开输入超限或包含多行，未启动操作。")
        try:
            return data[:-1].decode("utf-8").rstrip("\r")
        except UnicodeError:
            raise GuideError("private_setup_public_input_invalid", "公开输入编码无效，未启动操作。") from None

    def choose(self, title, options):
        self.show("\n" + title + "\n" + "".join(
            f"  {i}. {label}\n" for i, (_, label) in enumerate(options, 1)) + "  0. 取消\n")
        for _ in range(3):
            answer = self.line("请输入选项数字：")
            if answer == "0":
                return None
            if answer in [str(i) for i in range(1, len(options) + 1)]:
                return options[int(answer) - 1][0]
            self.show("请选择上面列出的数字；这里不输入密码或邮箱。\n")
        raise GuideError("private_setup_choice_invalid", "连续三次选项无效，未启动操作。")

    def path(self, prompt, kind):
        for _ in range(3):
            text = self.line(prompt + "（可用~/，不要加引号；0取消）：")
            if text == "0":
                return None
            try:
                path = Path(text).expanduser()
            except (RuntimeError, ValueError, OSError):
                self.show("路径无法展开，请核对格式。\n")
                continue
            if not path.is_absolute():
                self.show("请填写绝对路径或以~/开头的路径。\n")
                continue
            if kind == "new":
                if path.exists() or path.is_symlink() or not path.parent.is_dir():
                    self.show("新目录必须尚不存在且父目录已存在。已有部署请选择已有配置测试。\n")
                    continue
            elif not path.is_file():
                self.show("文件不存在，请核对路径。这里只选择公共文件，不输入文件内容。\n")
                continue
            return str(path)
        raise GuideError("private_setup_public_path_invalid", "路径未通过检查，未启动操作。")

    def digest(self, prompt):
        for _ in range(3):
            value = self.line(prompt + "（64位小写hex，0取消）：")
            if value == "0":
                return None
            if len(value) == 64 and all(c in "0123456789abcdef" for c in value):
                return value
            self.show("请使用独立保存的64位值；向导不会从待验文件计算或补齐。\n")
        raise GuideError("private_setup_public_digest_invalid", "部署标识或独立摘要无效，未启动操作。")


LABELS = {
    "authority": {
        "none": "没有／不确定（尚未确认有独立状态环境，通常选此项）",
        "separate-system": "已有独立机器或独立系统账号，可保存不随应用快照回退的状态",
        "state-service": "已有受保护的独立状态服务",
        "hardware": "已有可用于保存当前状态的硬件能力",
    },
    "mail": {
        "not-configured": "尚未用Ekdys完成邮件配置，或不确定",
        "configured": "已完成Ekdys邮件配置，并独立保存相关收据",
    },
    "target": {
        "none": "暂时不指定／不确定",
        "linux-arm64": "Linux／NAS，ARM64处理器",
        "linux-x64": "Linux／NAS，x86-64处理器",
        "macos-arm64": "macOS，Apple芯片（M系列）",
        "windows": "Windows",
        "android": "Android",
        "ios": "iPhone／iPad（iOS）",
    },
    "second_endpoint": {"no": "没有／暂未准备", "yes": "有另一台由自己控制、可用于测试的设备"},
}


def run(args, availability):
    deadline = time.monotonic() + 900
    report = copy(args)
    with Guide(deadline) as ui:
        ui.show("\nEkdys 本机准备向导\n固定顺序：1.环境信息 → 2.邮件准备 → 3.私密操作与结果。\n"
                "本向导只读公开选择；密码、邮箱、授权码等稍后由受信Rust私密终端读取。\n")
        titles = {"authority": "第1步 1/4 是否已有独立保存当前状态的环境？普通同盘文件／hash不算。",
                  "mail": "第1步 2/4 Ekdys邮件配置是否已经完成？",
                  "target": "第1步 3/4 下一步希望使用哪种设备测试？这里只记录类型。",
                  "second_endpoint": "第1步 4/4 是否有第二个测试端点？"}
        for name, choices in availability.items():
            value = ui.choose(titles[name], [(v, LABELS[name][v]) for v in choices])
            if value is None:
                ui.show("已取消当前步骤；没有启动产品操作。\n")
                return
            setattr(report, name, value)
        report.area = "inputs"
    yield report
    # The declaration has already been safely written and closed. Cancellation
    # or failure of the later mail step never discards this earlier result.
    selected = copy(args)
    action = "setup" if report.mail == "not-configured" else "test"
    with Guide(deadline) as ui:
        ui.show("\n第1步环境摘要已保存。第2步只在你确认后继续真实邮件准备。\n")
        description = ("尚未配置：接下来需要新部署目录、公共CA文件，随后进入原私密终端初始化。"
                       if action == "setup" else
                       "已有配置：接下来需要密文路径、独立保存的收据及公共CA文件，随后验证一次收件。")
        ui.show(description + "\n")
        proceed = ui.choose("现在继续邮件步骤吗？", [
            ("later", "暂不进行，保留环境摘要并结束（资料未备齐时选此项）"),
            ("now", "现在按提示继续邮件步骤"),
        ])
        if proceed != "now":
            ui.show("本次引导结束；环境摘要已保留，没有启动邮件操作。\n")
            return
        selected.area, selected.mode = "mail", action
        # An explicitly selected --log belongs to the environment report.
        # The real operation gets its own fresh log, never overwrites that one.
        selected.log = (args.log.with_name(args.log.stem + "-mail" + args.log.suffix)
                        if args.log is not None else None)
        fields = [("directory", "用于新建部署的目录", "new")] if action == "setup" else [
            ("administrator", "已有管理员密文文件路径", "file"),
            ("deployment", "独立保存的部署标识", "digest"),
            ("administrator_hash", "独立保存的当前管理员记录摘要", "digest"),
            ("mail", "已有邮件配置密文文件路径", "file"),
            ("mail_hash", "独立保存的当前邮件配置摘要", "digest"),
        ]
        fields.append(("roots", "独立可信的公共SMTP CA证书PEM文件路径（不是私钥）", "file"))
        for name, prompt, kind in fields:
            value = ui.digest(prompt) if kind == "digest" else ui.path(prompt, kind)
            if value is None:
                ui.show("已取消邮件步骤；环境摘要已保留，没有启动邮件操作。\n")
                return
            setattr(selected, name, value)
        ui.show("\n第3步：接下来进入原Rust私密终端，输入将不回显。\n"
                "确认词含义：PRIVATE=确认私密终端；CREATE=明确新建；SAVED=已独立保存显示的材料；\n"
                "TEST=选择单封测试；SEND ONCE=确认向选定收件箱发送一次。请在对应提示出现后输入。\n"
                "显示的根、恢复seed、密码和收据请自行独立保存，脚本无法替你找回。\n"
                "配置完成可以跳过TEST；实际收件验收须输入收到的验证码。\n")
    yield selected
