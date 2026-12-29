//! An official, plain-text announcement for the selected deployment.
use ekdys_core::encoding::parse_hex;
use serde::{Deserialize, Serialize};

pub const READ: u8 = 9;
pub const MAX_TEXT_BYTES: usize = 1024;
pub const MAX_BYTES: usize = crate::conversation::FRAME_BYTES - super::session::HEADER_BYTES;
pub const MAX_TITLE_BYTES: usize = 64;
pub const MAX_RULES: usize = 12;
pub const MAX_RECIPIENTS: usize = 12;
pub const MAX_TIME: u64 = 4_102_444_800_000;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    Dialog,
    Toast,
}

impl Style {
    fn max_bytes(self) -> usize {
        match self {
            Self::Dialog => MAX_TEXT_BYTES,
            Self::Toast => 240,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "operation", rename_all = "lowercase", deny_unknown_fields)]
pub enum Change {
    List,
    Create {
        style: Style,
        title: String,
        text: String,
        trigger: Trigger,
        at: Option<u64>,
        #[serde(deserialize_with = "read_recipients")]
        recipients: Option<Vec<String>>,
    },
    Remove {
        id: String,
    },
}

/// Requires an explicit audience field. A JSON null selects every account.
pub fn read_recipients<'de, D: serde::Deserializer<'de>>(
    reader: D,
) -> Result<Option<Vec<String>>, D::Error> {
    Option::deserialize(reader)
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    Immediate,
    Scheduled,
    Daily,
    FirstConnection,
}

impl Trigger {
    pub fn validate(self, at: Option<u64>) -> Result<(), &'static str> {
        match (self, at) {
            (Self::Immediate | Self::FirstConnection, None) => Ok(()),
            (Self::Scheduled | Self::Daily, Some(at)) if (1..=MAX_TIME).contains(&at) => Ok(()),
            _ => Err("announcement_schedule_invalid"),
        }
    }
}

impl Change {
    pub fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::List => Ok(()),
            Self::Create {
                style,
                title,
                text,
                trigger,
                at,
                recipients,
            } => {
                validate_text(*style, text)?;
                validate_title(title)?;
                validate_recipients(recipients.as_deref())?;
                trigger.validate(*at)
            }
            Self::Remove { id } if valid_id(id) => Ok(()),
            Self::Remove { .. } => Err("announcement_invalid"),
        }
    }
}

pub fn validate_recipients(recipients: Option<&[String]>) -> Result<(), &'static str> {
    validate_audience(recipients, MAX_RECIPIENTS)
}

/// A server-captured directory snapshot may contain more members than a manually selected list.
pub fn validate_audience(recipients: Option<&[String]>, limit: usize) -> Result<(), &'static str> {
    if recipients.is_some_and(|recipients| {
        recipients.is_empty()
            || recipients.len() > limit
            || recipients.iter().enumerate().any(|(index, id)| {
                ekdys_core::encoding::parse_user_id(id).is_none()
                    || recipients[..index].contains(id)
            })
    }) {
        Err("announcement_recipients_invalid")
    } else {
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Announcement {
    pub id: String,
    pub style: Style,
    pub title: String,
    pub published_at: u64,
    pub text: String,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Poll {
    pub ack: Option<String>,
    pub showing: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<HistoryRequest>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryRequest {
    pub rule: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Summary {
    pub id: String,
    pub title: String,
    pub published_at: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct History {
    pub entries: Vec<Summary>,
    pub notice: Option<Announcement>,
}

impl Poll {
    pub fn validate(&self) -> Result<(), &'static str> {
        if let Some(history) = &self.history {
            return if self.ack.is_none()
                && self.showing.is_none()
                && history.rule.as_deref().is_none_or(valid_id)
            {
                Ok(())
            } else {
                Err("announcement_invalid")
            };
        }
        if [&self.ack, &self.showing]
            .into_iter()
            .flatten()
            .all(|id| valid_id(id))
        {
            Ok(())
        } else {
            Err("announcement_invalid")
        }
    }
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Delivery {
    pub active: bool,
    pub notice: Option<Announcement>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<History>,
}

pub fn response(
    prefix: &[u8; super::session::HEADER_BYTES],
    delivery: &Option<Delivery>,
) -> Result<zeroize::Zeroizing<Vec<u8>>, &'static str> {
    super::json_frame(prefix, delivery, MAX_BYTES + prefix.len())
        .map_err(|_| "announcement_invalid")
}

pub fn parse(bytes: &[u8]) -> Result<Option<Delivery>, &'static str> {
    if bytes.len() > MAX_BYTES {
        return Err("announcement_invalid");
    }
    let value: Option<ekdys_core::JsonObject<Delivery>> =
        serde_json::from_slice(bytes).map_err(|_| "announcement_invalid")?;
    value
        .map(|ekdys_core::JsonObject(delivery)| {
            if delivery.active && delivery.notice.is_some() {
                return Err("announcement_invalid");
            }
            if let Some(notice) = &delivery.notice {
                validate_notice(notice)?;
            }
            if let Some(history) = &delivery.history {
                if delivery.active
                    || delivery.notice.is_some()
                    || history.entries.len() > MAX_RULES
                    || (history.notice.is_some() && !history.entries.is_empty())
                {
                    return Err("announcement_invalid");
                }
                for (index, entry) in history.entries.iter().enumerate() {
                    validate_summary(&entry.id, &entry.title, entry.published_at)?;
                    if history.entries[..index]
                        .iter()
                        .any(|old| old.id == entry.id)
                    {
                        return Err("announcement_invalid");
                    }
                }
                if let Some(notice) = &history.notice {
                    validate_notice(notice)?;
                }
            }
            Ok(delivery)
        })
        .transpose()
}

fn validate_notice(notice: &Announcement) -> Result<(), &'static str> {
    validate_summary(&notice.id, &notice.title, notice.published_at)?;
    validate_text(notice.style, &notice.text)
}

fn validate_summary(id: &str, title: &str, published_at: u64) -> Result<(), &'static str> {
    if !valid_id(id) || !(1..=MAX_TIME).contains(&published_at) {
        return Err("announcement_invalid");
    }
    validate_title(title)
}

pub fn validate_title(title: &str) -> Result<(), &'static str> {
    if title.len() <= MAX_TITLE_BYTES
        && title.trim() == title
        && ekdys_core::valid_display_title(title)
    {
        Ok(())
    } else {
        Err("announcement_invalid")
    }
}

pub fn valid_id(id: &str) -> bool {
    parse_hex::<16>(id).is_some_and(|id| id != [0; 16])
}

pub fn validate_text(style: Style, text: &str) -> Result<(), &'static str> {
    if text.is_empty()
        || text.len() > style.max_bytes()
        || text.trim() != text
        || !text.chars().any(|ch| {
            !ch.is_whitespace() && !matches!(ch, '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}')
        })
        || text.chars().any(|ch| {
            (ch.is_control() && ch != '\n')
                || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return Err("announcement_invalid");
    }
    Ok(())
}
