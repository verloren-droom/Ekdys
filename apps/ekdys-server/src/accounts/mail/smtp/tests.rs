use super::super::{MailError, VerificationMail};
use super::*;
use rustls::{ServerConfig, ServerConnection, pki_types::PrivateKeyDer};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    process::Command,
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant},
};

pub(in crate::accounts) fn pki() -> (Vec<u8>, Arc<ServerConfig>) {
    let generated = Command::new("openssl")
        .args([
            "req",
            "-config",
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tests/fixtures/tls/openssl.cnf"
            ),
            "-x509",
            "-newkey",
            "ec",
            "-pkeyopt",
            "ec_paramgen_curve:prime256v1",
            "-pkeyopt",
            "ec_param_enc:named_curve",
            "-nodes",
            "-subj",
            "/CN=smtp.example.test",
            "-addext",
            "subjectAltName=DNS:smtp.example.test",
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-addext",
            "keyUsage=critical,digitalSignature",
            "-addext",
            "extendedKeyUsage=serverAuth",
            "-days",
            "1",
            "-keyout",
            "/dev/stdout",
            "-out",
            "/dev/stdout",
        ])
        .output()
        .unwrap();
    assert!(generated.status.success());
    let mut material = generated.stdout;
    let cert = CertificateDer::pem_slice_iter(&material)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let key = PrivateKeyDer::from_pem_slice(&material).unwrap();
    let start = material
        .windows(27)
        .position(|v| v == b"-----BEGIN CERTIFICATE-----")
        .unwrap();
    let roots = material[start..].to_vec();
    material.fill(0);
    let server =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(cert, key)
            .unwrap();
    (roots, Arc::new(server))
}
fn configuration() -> SmtpConfiguration {
    SmtpConfiguration::from_json(
        br#"{"version":1,"host":"smtp.example.test","address":"8.8.8.8","port":465}"#,
    )
    .unwrap()
}

#[test]
fn tls_smtp_rejections_unknown_delivery_and_legal_recovery() {
    use ekdys_peer::account::registration::MailTemplate;
    let custom_subject = "欢迎使用 Ekdys · 邮箱注册及新账号验证通知".to_owned();
    let custom_body = "注册申请已批准\n验证码：{{code}}\n请妥善保管。";
    let (roots, server) = pki();
    for (mode, error) in [
        ("accept", None),
        ("custom", None),
        ("verify", None),
        ("oauth2-verify", None),
        ("verify-denied", Some(MailError::NotSent)),
        ("oauth2", None),
        ("oauth2-missing-upgrade", Some(MailError::NotSent)),
        ("oauth2-upgrade-rejected", Some(MailError::NotSent)),
        ("oauth2-wrong-name", Some(MailError::NotSent)),
        ("oauth2-no-xoauth2", Some(MailError::NotSent)),
        ("oauth2-invalid-token", Some(MailError::NotSent)),
        ("recovery", None),
        ("email-change", None),
        ("no-login", Some(MailError::NotSent)),
        ("auth", Some(MailError::NotSent)),
        ("recipient", Some(MailError::NotSent)),
        ("lost", Some(MailError::DeliveryUnknown)),
        ("rejected", Some(MailError::NotSent)),
        ("oversize", Some(MailError::NotSent)),
        ("wrong-name", Some(MailError::NotSent)),
        ("cancel-after-data", Some(MailError::DeliveryUnknown)),
        ("accept", None),
    ] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut plan = SmtpPlan::new(configuration(), &roots).unwrap();
        plan.endpoint.address = Ipv4Addr::LOCALHOST;
        plan.endpoint.port = port;
        if mode.ends_with("wrong-name") {
            plan.endpoint.host = "wrong.example.test".into();
        }
        let oauth2 = mode.starts_with("oauth2");
        let auth = if oauth2 {
            SmtpMode::StartTlsOAuth2
        } else {
            SmtpMode::ImplicitTlsLogin
        };
        plan.endpoint.mode = auth;
        let authorization = if oauth2 {
            "synthetic-token"
        } else {
            "synthetic-app-password"
        };
        let credentials = SmtpCredentials::new(
            Zeroizing::new("sender@example.test".into()),
            Zeroizing::new(authorization.into()),
            auth,
        )
        .unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let signal = cancel.clone();
        let server = server.clone();
        let expected_subject = custom_subject.clone();
        let owner = thread::spawn(move || -> std::io::Result<()> {
            let (socket, _) = listener.accept()?;
            socket.set_read_timeout(Some(Duration::from_secs(2)))?;
            socket.set_write_timeout(Some(Duration::from_secs(2)))?;
            let socket = if oauth2 {
                let mut stream = BufReader::new(socket);
                stream.get_mut().write_all(b"220 synthetic\r\n")?;
                let mut line = String::new();
                stream.read_line(&mut line)?;
                assert_eq!(line, "EHLO ekdys.invalid\r\n");
                if mode == "oauth2-missing-upgrade" {
                    // An advertised authentication method alone cannot downgrade the transport.
                    stream.get_mut().write_all(b"250 AUTH XOAUTH2 LOGIN\r\n")?;
                    line.clear();
                    assert_eq!(stream.read_line(&mut line)?, 0);
                    return Ok(());
                }
                stream
                    .get_mut()
                    .write_all(b"250-synthetic\r\n250 STARTTLS\r\n")?;
                line.clear();
                stream.read_line(&mut line)?;
                assert_eq!(line, "STARTTLS\r\n");
                if mode == "oauth2-upgrade-rejected" {
                    stream.get_mut().write_all(b"454 upgrade rejected\r\n")?;
                    line.clear();
                    assert_eq!(stream.read_line(&mut line)?, 0);
                    return Ok(());
                }
                stream.get_mut().write_all(b"220 upgrade\r\n")?;
                assert!(stream.buffer().is_empty());
                stream.into_inner()
            } else {
                socket
            };
            let mut stream = BufReader::new(StreamOwned::new(
                ServerConnection::new(server).unwrap(),
                socket,
            ));
            macro_rules! send {
                ($v:expr) => {{
                    stream.get_mut().write_all($v)?;
                    stream.get_mut().flush()?;
                }};
            }
            macro_rules! line {
                () => {{
                    let mut s = String::new();
                    stream.read_line(&mut s)?;
                    s
                }};
            }
            if !oauth2 {
                send!(b"220 synthetic\r\n");
            }
            assert_eq!(line!(), "EHLO ekdys.invalid\r\n");
            if mode == "oversize" {
                send!(&[b'x'; 513]);
                return Ok(());
            }
            if mode == "no-login" {
                send!(b"250 AUTH PLAIN\r\n");
                return Ok(());
            }
            if oauth2 {
                if mode == "oauth2-no-xoauth2" {
                    send!(b"250 AUTH LOGIN\r\n");
                    let mut unexpected = [0];
                    match std::io::Read::read(&mut stream, &mut unexpected) {
                        Ok(0) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {}
                        result => panic!("unexpected input after OAuth2 rejection: {result:?}"),
                    }
                    return Ok(());
                }
                send!(b"250-synthetic\r\n250 AUTH XOAUTH2 LOGIN\r\n");
                let line = line!();
                let secret = line
                    .strip_prefix("AUTH XOAUTH2 ")
                    .unwrap()
                    .strip_suffix("\r\n")
                    .unwrap();
                assert_eq!(
                    data_encoding::BASE64.decode(secret.as_bytes()).unwrap(),
                    b"user=sender@example.test\x01auth=Bearer synthetic-token\x01\x01"
                );
                if mode == "oauth2-invalid-token" {
                    send!(b"535 denied\r\n");
                    let mut unexpected = [0];
                    match std::io::Read::read(&mut stream, &mut unexpected) {
                        Ok(0) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {}
                        result => panic!("unexpected input after OAuth2 rejection: {result:?}"),
                    }
                    return Ok(());
                }
            } else {
                send!(b"250-synthetic\r\n250 AUTH LOGIN PLAIN\r\n");
                assert_eq!(line!(), "AUTH LOGIN\r\n");
                send!(b"334 VXNlcm5hbWU6\r\n");
                assert_eq!(
                    line!(),
                    format!(
                        "{}\r\n",
                        data_encoding::BASE64.encode(b"sender@example.test")
                    )
                );
                send!(b"334 UGFzc3dvcmQ6\r\n");
                assert_eq!(
                    line!(),
                    format!(
                        "{}\r\n",
                        data_encoding::BASE64.encode(b"synthetic-app-password")
                    )
                );
                if mode == "auth" {
                    send!(b"535 denied\r\n");
                    return Ok(());
                }
            }
            send!(b"235 authenticated\r\n");
            assert_eq!(line!(), "MAIL FROM:<sender@example.test>\r\n");
            if mode == "verify-denied" {
                send!(b"553 sender denied\r\n");
                return Ok(());
            }
            send!(b"250 ok\r\n");
            if mode.ends_with("verify") {
                assert_eq!(line!(), "RSET\r\n");
                send!(b"250 reset\r\n");
                return Ok(());
            }
            assert_eq!(line!(), "RCPT TO:<recipient@example.test>\r\n");
            if mode == "recipient" {
                send!(b"550 denied\r\n");
                return Ok(());
            }
            send!(b"250 ok\r\n");
            assert_eq!(line!(), "DATA\r\n");
            send!(b"354 continue\r\n");
            let mut mail = String::new();
            loop {
                let s = line!();
                if s == ".\r\n" {
                    break;
                }
                if s.is_empty() {
                    return Err(std::io::ErrorKind::UnexpectedEof.into());
                }
                mail.push_str(&s);
                assert!(mail.len() <= 2048);
            }
            let (headers, body) = mail.split_once("\r\n\r\n").unwrap();
            assert!(headers.contains("From: <sender@example.test>"));
            let text = data_encoding::BASE64
                .decode(body.replace("\r\n", "").as_bytes())
                .unwrap();
            assert!(std::str::from_utf8(&text).unwrap().contains("12345678"));
            if mode == "custom" {
                let mut words = headers
                    .lines()
                    .skip_while(|line| !line.starts_with("Subject: "));
                let first = words.next().unwrap();
                assert!(first.len() <= 78);
                let pieces = std::iter::once(first.strip_prefix("Subject: ").unwrap()).chain(
                    words
                        .by_ref()
                        .take_while(|line| line.starts_with(' '))
                        .map(str::trim),
                );
                let decoded = pieces
                    .map(|word| {
                        assert!(word.len() <= 75);
                        let bytes = data_encoding::BASE64
                            .decode(
                                word.strip_prefix("=?UTF-8?B?")
                                    .unwrap()
                                    .strip_suffix("?=")
                                    .unwrap()
                                    .as_bytes(),
                            )
                            .unwrap();
                        String::from_utf8(bytes).unwrap()
                    })
                    .collect::<Vec<_>>();
                assert!(decoded.len() > 1);
                assert_eq!(decoded.concat(), expected_subject);
                assert_eq!(
                    text,
                    custom_body.replace("{{code}}", "12345678").into_bytes()
                );
            }
            if mode == "recovery" {
                assert!(headers.contains(
                    &data_encoding::BASE64.encode("Ekdys 普通账号恢复验证码".as_bytes())
                ));
                assert!(
                    std::str::from_utf8(&text)
                        .unwrap()
                        .starts_with("普通账号恢复验证码：")
                );
                assert!(!std::str::from_utf8(&text).unwrap().contains("邮箱注册"));
            }
            if mode == "email-change" {
                assert!(
                    headers
                        .contains(&data_encoding::BASE64.encode("Ekdys 更换邮箱验证码".as_bytes()))
                );
                let text = std::str::from_utf8(&text).unwrap();
                assert!(text.starts_with("更换邮箱验证码："));
                assert!(text.contains("撤销旧密码及全部设备"));
                assert!(!text.contains("邮箱注册"));
            }
            if mode == "lost" {
                return Ok(());
            }
            if mode == "cancel-after-data" {
                signal.store(true, std::sync::atomic::Ordering::Release);
            }
            send!(if mode == "rejected" {
                b"550 denied\r\n".as_slice()
            } else {
                b"250 queued\r\n".as_slice()
            });
            Ok(())
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        let control = MailControl::new(deadline, &cancel);
        if mode.contains("verify") {
            assert_eq!(
                plan.exchange(None, &control, &credentials, &|| Ok(()))
                    .is_ok(),
                error.is_none()
            );
            owner.join().unwrap().unwrap();
            continue;
        }
        let mailer =
            super::super::VerificationMailer::with_transport(plan.with_credentials(credentials));
        let mut mail = VerificationMail::new(
            Zeroizing::new("recipient@example.test".into()),
            Zeroizing::new("12345678".into()),
            deadline,
        )
        .unwrap();
        if mode == "recovery" {
            mail.purpose = super::super::MailPurpose::Recovery;
        }
        if mode == "email-change" {
            mail.purpose = super::super::MailPurpose::EmailChange;
        }
        let custom = (mode == "custom").then(|| MailTemplate {
            subject: custom_subject.clone(),
            body: custom_body.into(),
        });
        assert_eq!(
            mailer
                .send_with_template(mail, &control, custom.as_ref())
                .err(),
            error,
            "{mode}"
        );
        let peer = owner.join().unwrap();
        if !mode.ends_with("wrong-name") && mode != "cancel-after-data" {
            peer.unwrap();
        }
    }
}

#[test]
fn settings_and_credentials_reject_injection_private_targets_and_unknown_fields() {
    for input in [
        r#"{"version":1,"host":"smtp.example.test","address":"127.0.0.1","port":465}"#,
        r#"{"version":1,"host":"smtp.example.test","address":"8.8.8.8","port":0}"#,
        r#"{"version":1,"host":"smtp.example.test","address":"8.8.8.8","port":465,"verifyTls":false}"#,
        r#"{"version":1,"host":"smtp.example.test","host":"other.test","address":"8.8.8.8","port":465}"#,
    ] {
        assert!(SmtpConfiguration::from_json(input.as_bytes()).is_err());
    }
    for (mailbox, password) in [
        ("from@example.test\r\nTo: other@example.test", "safe"),
        ("from@example.test", "bad\r\n"),
        ("from@example.test", ""),
    ] {
        assert!(
            SmtpCredentials::new(
                Zeroizing::new(mailbox.into()),
                Zeroizing::new(password.into()),
                SmtpMode::ImplicitTlsLogin
            )
            .is_err()
        );
    }
    assert!(SmtpPlan::new(configuration(), b"").is_err());
}

#[test]
fn smtp_dates_cover_epoch_leap_centuries_and_the_last_supported_second() {
    for (seconds, expected) in [
        (0, "Thu, 01 Jan 1970 00:00:00 +0000"),
        (951782400, "Tue, 29 Feb 2000 00:00:00 +0000"),
        (4107542400, "Mon, 01 Mar 2100 00:00:00 +0000"),
        (253402300799, "Fri, 31 Dec 9999 23:59:59 +0000"),
    ] {
        assert_eq!(super::protocol::date_at(seconds).unwrap(), expected);
    }
    assert!(super::protocol::date_at(253402300800).is_err());
}
