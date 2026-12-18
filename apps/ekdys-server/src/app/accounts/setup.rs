//! Public deployment choices only. The account terminals own credentials,
//! confirmation and publication for both interactive and explicit commands.
use super::{terminal, users, write_stdout};
use ekdys_core::encoding::parse_hex;
use ekdys_private::terminal::{Console, summary};
use std::{ffi::OsString, path::PathBuf, time::Duration};

pub(super) const USAGE: &str = "\
usage: ekdys-server setup [--log NEW_FILE] [COMMAND]
直接运行进入中文配置向导。密钥、密码和邮箱只在本机私密终端输入。
  admin init NEW_DIRECTORY
  mail init NEW_DIRECTORY TRUST_ROOTS_PEM
  mail configure ADMIN_FILE DEPLOYMENT ADMIN_HASH MAIL_FILE new|MAIL_HASH TRUST_ROOTS_PEM
  mail sender|limits|finish-initialization|test ADMIN_FILE DEPLOYMENT ADMIN_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM
  users init ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE
  users finish-initialization|limits|inspect|media-history|media-permission ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH
  users disable|revoke-devices ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH USER_ID
  users decide-client-certificate ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH USER_ID GENERATION FINGERPRINT approve|reject
  users register|recover ADMIN_FILE DEPLOYMENT ADMIN_HASH USER_FILE USER_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM
  users change-email USER_FILE DEPLOYMENT USER_HASH MAIL_FILE MAIL_HASH TRUST_ROOTS_PEM
media-permission 需要启用 media 的服务端。摘要文件可选，仅新建。
";

pub(super) const TIMEOUT: Duration = Duration::from_secs(900);

pub(super) fn run(args: &[OsString]) -> Result<(), &'static str> {
    if matches!(args, [flag] if flag == "--help") {
        return write_stdout(format_args!("{USAGE}"));
    }
    let (log, args) = summary::split(args);
    let selected;
    let args = if args.is_empty() {
        let mut console = Console::open(TIMEOUT)?;
        let selection = guide(&console);
        console.restore()?;
        let Some(command) = selection? else {
            return Ok(());
        };
        selected = command;
        &selected[..]
    } else {
        args
    };
    match args.first().and_then(|arg| arg.to_str()) {
        Some("admin" | "mail") => terminal::command(args, log),
        Some("users") => users::terminal::command(args, log),
        _ => Err(USAGE),
    }
}

fn guide(console: &Console) -> Result<Option<Vec<OsString>>, &'static str> {
    console.show("Ekdys 服务端配置\n  1. 只创建管理员\n  2. 创建管理员并配置发信邮箱\n  3. 测试已有邮箱配置\n  0. 取消\n输入不回显。每一步均可输入 0 取消。\n".as_bytes())?;
    const DIRECTORY: (&str, Field) = ("用于新建部署的目录", Field::NewDirectory);
    const CA: (&str, Field) = ("公共 SMTP CA 证书 PEM 文件路径", Field::File);
    const TEST: &[(&str, Field)] = &[
        ("已有管理员密文文件路径", Field::File),
        ("独立保存的部署标识", Field::Digest),
        ("独立保存的当前管理员记录摘要", Field::Digest),
        ("已有邮件配置密文文件路径", Field::File),
        ("独立保存的当前邮件配置摘要", Field::Digest),
        CA,
    ];
    let (area, action, fields): (_, _, &[(&str, Field)]) = loop {
        match console.line("请选择操作：", 16)?.as_str() {
            "0" => return Ok(None),
            "1" => break ("admin", "init", &[DIRECTORY]),
            "2" => break ("mail", "init", &[DIRECTORY, CA]),
            "3" => break ("mail", "test", TEST),
            _ => console.show("请输入上方的选项数字。\n".as_bytes())?,
        }
    };
    let mut args = vec![area.into(), action.into()];
    console.show("路径可使用绝对路径或 ~/，含空格时直接输入。\n".as_bytes())?;
    for (prompt, field) in fields {
        let Some(value) = field.read(console, prompt)? else {
            return Ok(None);
        };
        args.push(value);
    }
    console.show("请按提示确认。PRIVATE 确认终端私密，CREATE 确认新建，SAVED 表示已独立保存材料。\nTEST 选择收件测试，SEND ONCE 确认发送一次。\n".as_bytes())?;
    Ok(Some(args))
}

enum Field {
    NewDirectory,
    File,
    Digest,
}

impl Field {
    fn read(&self, console: &Console, label: &str) -> Result<Option<OsString>, &'static str> {
        let prompt = format!("{label}：");
        loop {
            let value = console.utf8_line(&prompt, 4096)?;
            if *value == "0" {
                return Ok(None);
            }
            if matches!(self, Self::Digest) {
                if parse_hex::<32>(&value).is_some() {
                    return Ok(Some(value.as_str().into()));
                }
                console.show("请填写独立保存的 64 位小写十六进制值。\n".as_bytes())?;
                continue;
            }
            let path = match value.strip_prefix("~/") {
                Some(rest) => std::env::home_dir()
                    .ok_or("setup_home_unavailable")?
                    .join(rest),
                None => PathBuf::from(value.as_str()),
            };
            if !path.is_absolute() {
                console.show("请填写绝对路径。\n".as_bytes())?;
            } else if matches!(self, Self::NewDirectory) {
                if path.parent().is_some_and(|parent| parent.is_dir())
                    && path
                        .symlink_metadata()
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                {
                    return Ok(Some(path.into_os_string()));
                }
                console.show("请在已有目录下选择尚未创建的新目录。\n".as_bytes())?;
            } else if path.is_file() {
                return Ok(Some(path.into_os_string()));
            } else {
                console.show("文件不存在，请核对路径。\n".as_bytes())?;
            }
        }
    }
}
