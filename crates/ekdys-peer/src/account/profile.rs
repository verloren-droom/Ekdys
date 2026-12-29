//! Presentation fields for the authenticated account.
use super::avatar;
use crate::Conversation;
use unicode_segmentation::UnicodeSegmentation;
use zeroize::Zeroizing;

pub const READ: u8 = 3;
pub const WRITE_NICKNAME: u8 = 11;
pub const MAX_NICKNAME_BYTES: usize = 128;

pub const WITHDRAW_AVATAR: u8 = 14;
pub const CHANGE_COOLDOWN_SECONDS: u64 = 60;

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum ReviewState {
    None,
    Published,
    Pending,
    Rejected,
    Withdrawn,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Moderation {
    pub avatar: ReviewState,
    pub nickname: ReviewState,
    pub avatar_wait: u64,
    pub nickname_wait: u64,
    pub submission: Option<String>,
}

pub struct Profile {
    pub moderation: Option<Moderation>,
    pub mailbox: Option<Zeroizing<String>>,
    pub nickname: Zeroizing<String>,
    pub pixels: Option<Zeroizing<Vec<u8>>>,
}

/// Reserved role names remain distinct from user-selected display text in both built-in languages.
pub fn reserved_nickname(value: &str) -> bool {
    let folded = folded_nickname(value);
    matches!(
        folded.as_str(),
        "管理员" | "管理員" | "administrator" | "admin"
    )
}

pub fn folded_nickname(value: &str) -> String {
    value
        .graphemes(true)
        .filter_map(|cluster| cluster.chars().next())
        .filter(|c| !c.is_whitespace())
        .map(|c| match c {
            '！'..='～' => char::from_u32(c as u32 - 0xfee0)
                .expect("fullwidth ASCII")
                .to_ascii_lowercase(),
            '理' => '理',
            _ => c.to_ascii_lowercase(),
        })
        .collect()
}

pub fn valid_nickname(value: &str) -> bool {
    value.is_empty()
        || (value.len() <= MAX_NICKNAME_BYTES
            && !value.starts_with(' ')
            && !value.ends_with(' ')
            && value
                .split(' ')
                .filter(|word| !word.is_empty())
                .any(|word| {
                    // A prefix absorbs isolated combining marks into its own grapheme.
                    let with_base = format!("a{word}");
                    with_base.graphemes(true).nth(1).is_some()
                })
            && !reserved_nickname(value)
            && ekdys_core::valid_display_title(value)
            && !value.chars().any(|c| {
                (c != ' ' && c.is_whitespace())
                    || matches!(c as u32,
                        0x0600..=0x0605 | 0x06dd | 0x070f | 0x0890..=0x0891 | 0x08e2 |
                        0x180b..=0x180f | 0x200c..=0x200d | 0xfe00..=0xfe0f |
                        0xfdd0..=0xfdef | 0xfff0..=0xfff8 | 0x110bd | 0x110cd | 0xe0000..=0xe0fff)
                    || (c as u32 & 0xffff) >= 0xfffe
            }))
}

pub(super) fn receive(
    conversation: &mut Conversation<'_, '_>,
    prefix: super::session::CommandHeader,
) -> Result<Option<Profile>, &'static str> {
    let invalid = "account_profile_invalid";
    let response = conversation.receive()?;
    match response.strip_prefix(prefix.bytes()) {
        Some([0]) => Ok(None),
        Some([1, present @ (0 | 1), fields @ ..]) => {
            let (mailbox, nickname) = if prefix.opcode() == READ {
                let (&length, fields) = fields.split_first().ok_or(invalid)?;
                let (mailbox, nickname) = fields
                    .split_at_checked(usize::from(length))
                    .ok_or(invalid)?;
                let mailbox = std::str::from_utf8(mailbox).map_err(|_| invalid)?;
                if !super::email::valid_mailbox(mailbox) {
                    return Err(invalid);
                }
                (Some(Zeroizing::new(mailbox.to_owned())), nickname)
            } else {
                (None, fields)
            };
            let nickname = std::str::from_utf8(nickname).map_err(|_| invalid)?;
            if !valid_nickname(nickname) {
                return Err(invalid);
            }
            let moderation = if prefix.opcode() == READ {
                let frame = conversation.receive()?;
                let data: Moderation = serde_json::from_slice(&frame).map_err(|_| invalid)?;
                if data.avatar_wait > CHANGE_COOLDOWN_SECONDS
                    || data.nickname_wait > CHANGE_COOLDOWN_SECONDS
                    || !matches!(
                        data.nickname,
                        ReviewState::None | ReviewState::Published | ReviewState::Rejected
                    )
                    || (data.avatar == ReviewState::Pending) != data.submission.is_some()
                    || data
                        .submission
                        .as_deref()
                        .is_some_and(|id| ekdys_core::encoding::parse_hex::<16>(id).is_none())
                {
                    return Err(invalid);
                }
                Some(data)
            } else {
                None
            };
            let pixels = if *present == 1 {
                Some(avatar::receive(conversation)?)
            } else {
                None
            };
            Ok(Some(Profile {
                moderation,
                mailbox,
                nickname: Zeroizing::new(nickname.to_owned()),
                pixels,
            }))
        }
        _ => Err(invalid),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn length_is_utf8_and_invisible_characters_are_rejected() {
        assert!(valid_nickname(""));
        assert!(valid_nickname("小 明"));
        assert!(valid_nickname(&"😀".repeat(32)));
        assert!(!valid_nickname(&"😀".repeat(33)));
        for input in [
            " ",
            " leading",
            "trailing ",
            "管理员",
            "管 理 员",
            "管理員",
            "管理员",
            "Administrator",
            "Ａｄｍｉｎ",
            "管\u{200b}理员",
            "\u{0301}",
            "管\u{0301}理员",
            "Adm\u{0301}in",
            "A\u{034f}dmin",
            "a\nb",
            "a\u{a0}b",
            "a\u{200b}b",
            "a\u{200d}b",
            "a\u{fe0f}b",
            "a\u{202e}b",
            "\u{2800}",
            "\u{3164}",
            "a\u{fff0}b",
        ] {
            assert!(!valid_nickname(input));
        }
    }
}
