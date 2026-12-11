//! Administrative decisions on ordinary account self-registration.
use ekdys_core::encoding::parse_hex;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

pub const MAIL_CODE: &str = "{{code}}";
pub const MAX_SUBJECT_BYTES: usize = 96;
pub const MAX_BODY_BYTES: usize = 512;
const MAX_MAIL_DOMAINS: usize = 16;
const MAX_MAIL_DOMAIN_BYTES: usize = 253;
const MAX_MAIL_DOMAINS_BYTES: usize = 2048;

/// Normalize a deployment's ordinary account email domains for exact matching.
pub fn normalize_mail_domains(domains: &mut [String]) -> Result<(), &'static str> {
    let invalid = "registration_mail_domains_invalid";
    if domains.len() > MAX_MAIL_DOMAINS {
        return Err(invalid);
    }
    let mut bytes = 0;
    for domain in &mut *domains {
        if domain.len() > MAX_MAIL_DOMAIN_BYTES
            || !domain.contains('.')
            || !super::email::valid_mail_domain(domain)
        {
            return Err(invalid);
        }
        bytes += domain.len();
        domain.make_ascii_lowercase();
    }
    if bytes > MAX_MAIL_DOMAINS_BYTES {
        return Err(invalid);
    }
    domains.sort_unstable();
    if domains.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(invalid);
    }
    Ok(())
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailTemplate {
    pub subject: String,
    pub body: String,
}

impl std::fmt::Debug for MailTemplate {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MailTemplate")
            .finish_non_exhaustive()
    }
}

impl MailTemplate {
    pub fn validate(&self) -> Result<(), &'static str> {
        let invalid = "registration_mail_template_invalid";
        let has_marker = |text: &str| text.contains("{{") || text.contains("}}");
        let (before, after) = self.body.split_once(MAIL_CODE).ok_or(invalid)?;
        if self.subject.len() > MAX_SUBJECT_BYTES
            || !ekdys_core::valid_display_title(&self.subject)
            || self.body.len() > MAX_BODY_BYTES
            || self.body.chars().any(|c| {
                (c.is_control() && c != '\n')
                    || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            || [self.subject.as_str(), before, after]
                .into_iter()
                .any(has_marker)
        {
            return Err(invalid);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Change {
    GetPolicy,
    GetMailDomains,
    SetMailDomains {
        domains: Vec<String>,
    },
    GetPendingCount,
    List {
        after: Option<String>,
    },
    Require {
        required: bool,
    },
    Decide {
        id: String,
        approved: bool,
    },
    GetMailTemplate,
    SetMailTemplate {
        revision: u32,
        #[serde(deserialize_with = "Option::deserialize")]
        template: Option<MailTemplate>,
    },
    GetMailSender,
    SetMailSender {
        revision: u32,
        sender: MailSender,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MailSender {
    pub mailbox: String,
    #[serde(
        serialize_with = "serialize_authorization",
        deserialize_with = "deserialize_authorization"
    )]
    pub authorization: Zeroizing<String>,
}

impl std::fmt::Debug for MailSender {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("MailSender").finish_non_exhaustive()
    }
}

impl MailSender {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !super::email::valid_mailbox(&self.mailbox)
            || !(1..=3072).contains(&self.authorization.len())
            || !self
                .authorization
                .bytes()
                .all(|byte| (33..=126).contains(&byte))
        {
            return Err("registration_mail_sender_invalid");
        }
        Ok(())
    }
}

fn serialize_authorization<S: serde::Serializer>(
    value: &str,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(value)
}

fn deserialize_authorization<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Zeroizing<String>, D::Error> {
    String::deserialize(deserializer).map(Zeroizing::new)
}

impl Change {
    pub fn validate(&self) -> Result<(), &'static str> {
        let id = match self {
            Self::List { after } => after.as_deref(),
            Self::Decide { id, .. } => Some(id.as_str()),
            Self::SetMailTemplate {
                template: Some(template),
                ..
            } => return template.validate(),
            Self::SetMailSender { sender, .. } => return sender.validate(),
            Self::SetMailDomains { domains } => {
                return normalize_mail_domains(&mut domains.clone());
            }
            _ => None,
        };
        if id.is_some_and(|id| parse_hex::<16>(id).is_none_or(|bytes| bytes == [0; 16])) {
            return Err("registration_request_invalid");
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    NotSubmitted,
    PendingApproval,
    Approved,
    Rejected,
}

impl Status {
    pub fn wire(self) -> u8 {
        match self {
            Self::PendingApproval => 3,
            Self::NotSubmitted => 4,
            Self::Approved => 5,
            Self::Rejected => 6,
        }
    }

    pub fn from_wire(value: u8) -> Option<Self> {
        match value {
            3 => Some(Self::PendingApproval),
            4 => Some(Self::NotSubmitted),
            5 => Some(Self::Approved),
            6 => Some(Self::Rejected),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Android,
    Ios,
    Linux,
    Macos,
    Windows,
    Other,
}

impl Platform {
    pub fn current() -> Self {
        match std::env::consts::OS {
            "android" => Self::Android,
            "ios" => Self::Ios,
            "linux" => Self::Linux,
            "macos" => Self::Macos,
            "windows" => Self::Windows,
            _ => Self::Other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::management::{Action, Request};

    #[test]
    fn registration_mail_template_validates_text_and_requires_explicit_reset() {
        for (subject, body) in [
            ("", MAIL_CODE),
            ("\u{200b}", MAIL_CODE),
            ("Title\r\nCc: other@example.test", MAIL_CODE),
            ("{{code}}", MAIL_CODE),
            ("Title", "No code"),
            ("Title", "{{code}} {{code}}"),
            ("Title", "{{url}} {{code}}"),
            ("Title", "{{code}}\u{202e}"),
            (&"密".repeat(33), MAIL_CODE),
            ("Title", &format!("{}{{{{code}}}}", "x".repeat(505))),
        ] {
            let action = Action::Registration(Change::SetMailTemplate {
                revision: 0,
                template: Some(MailTemplate {
                    subject: subject.into(),
                    body: body.into(),
                }),
            });
            assert!(matches!(
                Request::new(action),
                Err("registration_mail_template_invalid")
            ));
        }
        assert!(
            serde_json::from_str::<Change>(r#"{"operation":"set-mail-template","revision":1}"#)
                .is_err()
        );
        assert!(!Action::Registration(Change::GetMailTemplate).changes_state());
        let reset: Change = serde_json::from_str(
            r#"{"operation":"set-mail-template","revision":1,"template":null}"#,
        )
        .unwrap();
        assert!(Action::Registration(reset).changes_state());
        let action = Action::Registration(Change::SetMailTemplate {
            revision: 1,
            template: Some(MailTemplate {
                subject: "欢迎".into(),
                body: "Welcome!\nYour code is {{code}}.".into(),
            }),
        });
        assert_eq!(
            Request::parse(&Request::new(action.clone()).unwrap().bytes().unwrap())
                .unwrap()
                .action,
            action
        );
    }
}
