//! Bounded plugin contributions. Declarations never grant capabilities.

use super::{ApiExport, Capability, Manifest, ManifestError};
use serde::{Deserialize, Serialize, de};
use std::collections::{BTreeMap, HashSet};

pub const MAX_CONTRIBUTIONS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NavigationBadgeType {
    Mismatch,
    Count,
    Update,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum Contribution {
    #[serde(rename = "event.subscription")]
    EventSubscription { id: String, topic: String },
    #[serde(rename = "api.export")]
    ApiExport(ApiExport),
    #[serde(rename = "ui.navigation")]
    Navigation {
        label: String,
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        labels: BTreeMap<String, String>,
        #[serde(rename = "badgeOrder", skip_serializing_if = "Option::is_none")]
        badge_order: Option<[NavigationBadgeType; 3]>,
    },
    #[serde(rename = "ui.server-connection")]
    ServerConnection,
    #[serde(rename = "ui.administration")]
    Administration,
}

impl<'de> Deserialize<'de> for Contribution {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(tag = "type", deny_unknown_fields)]
        enum Descriptor {
            #[serde(rename = "event.subscription")]
            EventSubscription { id: String, topic: String },
            #[serde(rename = "api.export")]
            ApiExport(ApiExport),
            #[serde(rename = "ui.navigation")]
            Navigation {
                label: String,
                #[serde(default, deserialize_with = "read_labels")]
                labels: BTreeMap<String, String>,
                #[serde(rename = "badgeOrder", default, deserialize_with = "read_badge_order")]
                badge_order: Option<[NavigationBadgeType; 3]>,
            },
            #[serde(rename = "ui.server-connection")]
            ServerConnection {},
            #[serde(rename = "ui.administration")]
            Administration {},
        }
        let crate::JsonObject(descriptor) =
            crate::JsonObject::<Descriptor>::deserialize(deserializer)?;
        Ok(match descriptor {
            Descriptor::EventSubscription { id, topic } => Self::EventSubscription { id, topic },
            Descriptor::ApiExport(export) => Self::ApiExport(export),
            Descriptor::Navigation {
                label,
                labels,
                badge_order,
            } => Self::Navigation {
                label,
                labels,
                badge_order,
            },
            Descriptor::ServerConnection {} => Self::ServerConnection,
            Descriptor::Administration {} => Self::Administration,
        })
    }
}

fn read_badge_order<'de, D: de::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<[NavigationBadgeType; 3]>, D::Error> {
    let order = <[NavigationBadgeType; 3]>::deserialize(deserializer)?;
    if order[0] == order[1] || order[0] == order[2] || order[1] == order[2] {
        return Err(de::Error::custom("repeated navigation badge type"));
    }
    Ok(Some(order))
}

fn read_labels<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, String>, D::Error> {
    struct Labels;
    impl<'de> de::Visitor<'de> for Labels {
        type Value = BTreeMap<String, String>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("unique localized labels")
        }

        fn visit_map<M: de::MapAccess<'de>>(self, mut source: M) -> Result<Self::Value, M::Error> {
            let mut labels = BTreeMap::new();
            while let Some((language, label)) = source.next_entry()? {
                if labels.insert(language, label).is_some() {
                    return Err(de::Error::custom("invalid localized labels"));
                }
            }
            Ok(labels)
        }
    }
    deserializer.deserialize_map(Labels)
}

pub(super) fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 32
        && value.as_bytes()[0].is_ascii_lowercase()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// Validate a bounded single-line display label while preserving shaping joiners.
pub fn valid_display_title(label: &str) -> bool {
    valid_display_text(label, 128)
}

pub fn valid_display_text(label: &str, max_bytes: usize) -> bool {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c as u32,
            0x00ad | 0x034f | 0x061c | 0x115f..=0x1160 | 0x17b4..=0x17b5 |
            0x180e | 0x200b | 0x200e..=0x200f | 0x2028..=0x202e | 0x2060..=0x206f |
            0x2800 | 0x3164 | 0xffa0 | 0xfeff | 0xfff9..=0xfffb | 0x13430..=0x13455 |
            0x1bca0..=0x1bca3 | 0x1d173..=0x1d17a)
    };
    label.len() <= max_bytes
        && !label.chars().any(hidden)
        && label.chars().any(|c| {
            !c.is_whitespace()
                && !matches!(c as u32,
            0x180b..=0x180f | 0x200c..=0x200d | 0xfe00..=0xfe0f | 0xe0000..=0xe0fff)
        })
}

/// Subset used on the wire by the host, preview, and SDK. Requiring a
/// canonical spelling keeps equivalent tags from shadowing one another.
pub fn valid_locale_tag(value: &str) -> bool {
    let mut parts = value.split('-');
    let language = parts.next().unwrap_or_default();
    if !(2..=3).contains(&language.len()) || !language.bytes().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    let mut region = parts.next();
    if let Some(script) = region.filter(|part| part.len() == 4) {
        let bytes = script.as_bytes();
        if !bytes[0].is_ascii_uppercase() || !bytes[1..].iter().all(u8::is_ascii_lowercase) {
            return false;
        }
        region = parts.next();
    }
    region.is_none_or(|part| {
        (part.len() == 2 && part.bytes().all(|b| b.is_ascii_uppercase()))
            || (part.len() == 3 && part.bytes().all(|b| b.is_ascii_digit()))
    }) && parts.next().is_none()
}

#[test]
fn canonical_locale_tags_match_the_shared_fixtures() {
    let data: serde_json::Value =
        serde_json::from_str(include_str!("../../../../tests/fixtures/locales.json")).unwrap();
    for (case, expected) in [("valid", true), ("invalid", false)] {
        for tag in data[case].as_array().unwrap() {
            assert_eq!(valid_locale_tag(tag.as_str().unwrap()), expected, "{tag}");
        }
    }
}

impl Manifest {
    pub(super) fn validate_contributions(&self) -> Result<(), ManifestError> {
        if self.contributions.len() > MAX_CONTRIBUTIONS {
            return Err(ManifestError);
        }
        // The permission declarations define the existing exact app scope;
        // contributions cannot introduce another self-reported owner or target.
        let scope = self
            .permissions
            .iter()
            .find(|permission| permission.capability == Capability::EventSubscribe)
            .map(|permission| &permission.scope);
        let event_scope_valid = scope.is_some()
            && [Capability::EventRead, Capability::AppInvoke]
                .into_iter()
                .all(|capability| {
                    self.permissions.iter().any(|permission| {
                        permission.capability == capability && Some(&permission.scope) == scope
                    })
                });
        let mut ids = HashSet::new();
        let mut topics = HashSet::new();
        let mut operations = HashSet::new();
        let mut navigation = false;
        let mut server_connection = false;
        let mut administration = false;
        for contribution in &self.contributions {
            match contribution {
                Contribution::EventSubscription { id, topic } => {
                    if !event_scope_valid
                        || !identifier(id)
                        || !identifier(topic)
                        || !ids.insert(id)
                        || !topics.insert(topic)
                    {
                        return Err(ManifestError);
                    }
                }
                Contribution::ApiExport(export) => {
                    if self.target != "server"
                        || !export.valid()
                        || !operations.insert((&export.api, &export.operation))
                        || ![Capability::AppHandle, Capability::StorageRead].iter().all(
                            |capability| {
                                self.permissions.iter().any(|p| p.capability == *capability)
                            },
                        )
                    {
                        return Err(ManifestError);
                    }
                }
                Contribution::Navigation { label, labels, .. } => {
                    if navigation
                        || !valid_display_title(label)
                        || labels.iter().any(|(lang, text)| {
                            !valid_locale_tag(lang) || !valid_display_title(text)
                        })
                    {
                        return Err(ManifestError);
                    }
                    navigation = true;
                }
                Contribution::ServerConnection => {
                    if server_connection || self.target != "client" || self.name.len() > 64 {
                        return Err(ManifestError);
                    }
                    server_connection = true;
                }
                Contribution::Administration => {
                    if administration || self.target != "server" || self.name.len() > 64 {
                        return Err(ManifestError);
                    }
                    administration = true;
                }
            }
        }
        Ok(())
    }

    pub fn has_client_widget(&self) -> bool {
        self.target == "client" && self.navigation_label().is_some()
    }

    pub fn navigation_label(&self) -> Option<&str> {
        self.contributions
            .iter()
            .find_map(|contribution| match contribution {
                Contribution::Navigation { label, .. } => Some(label.as_str()),
                _ => None,
            })
    }

    pub fn navigation_labels(&self) -> Option<&BTreeMap<String, String>> {
        self.contributions.iter().find_map(|item| match item {
            Contribution::Navigation { labels, .. } if !labels.is_empty() => Some(labels),
            _ => None,
        })
    }

    pub fn navigation_badge_order(&self) -> Option<&[NavigationBadgeType; 3]> {
        self.contributions.iter().find_map(|item| match item {
            Contribution::Navigation { badge_order, .. } => badge_order.as_ref(),
            _ => None,
        })
    }

    pub fn has_server_connection(&self) -> bool {
        self.contributions
            .iter()
            .any(|item| matches!(item, Contribution::ServerConnection))
    }

    pub fn has_administration(&self) -> bool {
        self.contributions
            .iter()
            .any(|item| matches!(item, Contribution::Administration))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_badge_order_is_a_permutation() {
        let valid =
            r#"{"type":"ui.navigation","label":"Chat","badgeOrder":["update","count","mismatch"]}"#;
        let contribution: Contribution = serde_json::from_str(valid).unwrap();
        assert_eq!(serde_json::to_string(&contribution).unwrap(), valid);
        for order in [
            "null",
            "[]",
            r#"["count","count","update"]"#,
            r#"["count","update","external"]"#,
        ] {
            let value =
                format!(r#"{{"type":"ui.navigation","label":"Chat","badgeOrder":{order}}}"#);
            assert!(
                serde_json::from_str::<Contribution>(&value).is_err(),
                "{value}"
            );
        }
    }

    #[test]
    fn descriptor_requires_an_object_with_unique_type_id_and_topic_keys() {
        let valid = r#"{"type":"event.subscription","id":"on-message","topic":"message"}"#;
        let contribution: Contribution = serde_json::from_str(valid).unwrap();
        assert_eq!(serde_json::to_string(&contribution).unwrap(), valid);
        for invalid in [
            r#"["event.subscription","on-message","message"]"#,
            r#"{"type":"event.subscription","type":"event.subscription","id":"on-message","topic":"message"}"#,
            r#"{"type":"event.subscription","id":"on-message","id":"on-message","topic":"message"}"#,
            r#"{"type":"event.subscription","id":"on-message","topic":"message","topic":"message"}"#,
        ] {
            assert!(
                serde_json::from_str::<Contribution>(invalid).is_err(),
                "{invalid}"
            );
        }
    }
}
