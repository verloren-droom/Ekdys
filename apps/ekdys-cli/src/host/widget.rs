//! Bounded, in-memory widget state and stale-action rejection.
//! Snapshot reads and actions require current authorization in the creating Host.
//! Rendering, worker execution and final action authorization stay with callers.

use ekdys_core::{CallTicket, Capability, Host, MAX_JSON_BYTES, parse_json, valid_display_title};
use serde::{Deserialize, Serialize, de};
use serde_json::Value;
use std::{collections::BTreeMap, fmt, sync::Arc};

use super::CallError;

#[cfg(any(unix, windows))]
pub(crate) fn supports_widget(manifest: &ekdys_core::Manifest) -> bool {
    (manifest.has_client_widget()
        || manifest
            .permissions
            .iter()
            .any(|permission| permission.capability == Capability::Echo && permission.required))
        && manifest.permissions.iter().all(|permission| {
            permission.capability.device_operation()
                || matches!(
                    permission.capability,
                    Capability::Echo | Capability::AccountInvoke | Capability::BackgroundRun
                )
        })
}

const MAX_REVISION: u64 = 9_007_199_254_740_991;
const MAX_ITEM_TEXT_BYTES: usize = 512;
const MAX_ITEMS: usize = 12;
pub(crate) const ATTACHMENT_PART_BYTES: usize = 1536 / 4 * 3;
pub(crate) const TRANSFER_PAGE_BYTES: usize =
    ATTACHMENT_PART_BYTES * ATTACHMENT_PAGE_PARTS as usize;
const ATTACHMENT_PAGE_PARTS: u64 = 8;
const MAX_ATTACHMENT_COUNT: usize = 4;
const MAX_QUOTE_BYTES: usize = 96;
const MAX_LIST_VIEW_BYTES: usize = 15 * 1024;
const INVALID: &str = "invalid_widget_snapshot";
const STALE: &str = "stale_widget_action";

fn version_one<'de, D: de::Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    if f64::deserialize(d)? == 1.0 {
        Ok(1)
    } else {
        Err(de::Error::custom("unsupported widget version"))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WidgetSnapshot {
    #[serde(deserialize_with = "version_one")]
    widget_version: u8,
    state: Value,
    view: WidgetView,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WidgetView {
    text: String,
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    page: Option<WidgetPage>,
    #[serde(deserialize_with = "ekdys_core::deserialize_objects")]
    actions: Vec<WidgetAction>,
    #[serde(
        default,
        deserialize_with = "present_enum_name",
        skip_serializing_if = "Option::is_none"
    )]
    layout: Option<WidgetLayout>,
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    input: Option<WidgetTextInput>,
    #[serde(
        default,
        deserialize_with = "ekdys_core::deserialize_objects",
        skip_serializing_if = "Vec::is_empty"
    )]
    items: Vec<WidgetListItem>,
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    attachments: Option<WidgetAttachments>,
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    media: Option<WidgetMedia>,
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    navigation: Option<WidgetNavigation>,
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    tray_label: Option<String>,
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    sync_action: Option<String>,
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    notification_action: Option<String>,
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    shortcut_actions: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "ekdys_core::deserialize_objects",
        skip_serializing_if = "Vec::is_empty"
    )]
    status_items: Vec<WidgetStatusItem>,
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    badge: Option<WidgetBadge>,
    #[serde(
        default,
        deserialize_with = "ekdys_core::deserialize_objects",
        skip_serializing_if = "Vec::is_empty"
    )]
    settings: Vec<WidgetSetting>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    localizations: BTreeMap<String, WidgetLocalization>,
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    dialog: Option<WidgetDialog>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum WidgetPageType {
    Compose,
    Form,
    Menu,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WidgetPage {
    #[serde(rename = "type", deserialize_with = "enum_name")]
    page_type: WidgetPageType,
    title: String,
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    detail: Option<String>,
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    notice: Option<String>,
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    header_action: Option<String>,
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    back_action: Option<String>,
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    composer_action: Option<String>,
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    selected_action: Option<String>,
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    composer_status: Option<ComposerStatus>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ComposerStatus {
    label: String,
    #[serde(
        default,
        deserialize_with = "optional_count",
        skip_serializing_if = "Option::is_none"
    )]
    progress: Option<u32>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WidgetLocalization {
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    text: Option<String>,
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    tray_label: Option<String>,
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    navigation_label: Option<String>,
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    navigation_empty_text: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    labels: BTreeMap<String, String>,
}

fn valid_label_key(key: &str) -> bool {
    if matches!(
        key,
        "input"
            | "attachments.label"
            | "dialog.title"
            | "dialog.submit"
            | "dialog.filter"
            | "dialog.selection"
            | "page.title"
            | "page.detail"
            | "page.notice"
            | "page.composer-status"
    ) {
        return true;
    }
    let mut parts = key.split('.');
    let (Some(kind), Some(id)) = (parts.next(), parts.next()) else {
        return false;
    };
    valid_id(id)
        && matches!(
            (kind, parts.next(), parts.next()),
            ("item", None | Some("sender" | "quote-author"), None)
                | ("entry", None | Some("detail"), None)
                | ("action" | "indicator" | "setting" | "status", None, None)
        )
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WidgetDialog {
    title: String,
    close_action: String,
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    menu: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    submit_label: Option<String>,
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    blocked: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    picker: Option<DialogPicker>,
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    tabs: Option<DialogTabs>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DialogTabs {
    actions: Vec<String>,
    selected: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DialogPicker {
    filter_label: String,
    selection_label: String,
    selected: Vec<String>,
}

impl WidgetDialog {
    fn valid(&self, view: &WidgetView) -> bool {
        let valid_content = if view.input.is_some() {
            self.blocked.is_some()
                && self
                    .submit_label
                    .as_deref()
                    .is_some_and(valid_display_title)
                && self.tabs.is_none()
                && view
                    .navigation
                    .as_ref()
                    .is_some_and(|navigation| match &self.picker {
                        None => navigation.items.len() <= 8,
                        Some(picker) => {
                            view.items.is_empty()
                                && navigation.selected.is_none()
                                && (picker.selected.is_empty()
                                    || navigation.valid_targets(&picker.selected))
                                && valid_display_title(&picker.filter_label)
                                && valid_display_title(&picker.selection_label)
                        }
                    })
        } else {
            self.blocked.is_none() && self.submit_label.is_none() && self.picker.is_none()
        };
        view.layout.is_none()
            && valid_content
            && self.menu.is_none_or(|menu| {
                menu && view.input.is_none() && view.navigation.is_none() && self.tabs.is_none()
            })
            && view
                .actions
                .iter()
                .any(|action| action.id == self.close_action)
            && valid_display_title(&self.title)
            && self.tabs.as_ref().is_none_or(|tabs| {
                (2..=4).contains(&tabs.actions.len())
                    && tabs.actions.contains(&tabs.selected)
                    && tabs.actions.iter().enumerate().all(|(index, id)| {
                        id != &self.close_action
                            && !tabs.actions[..index].contains(id)
                            && view.actions.iter().any(|action| &action.id == id)
                    })
            })
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WidgetTextInput {
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    https: Option<String>,
    id: String,
    label: String,
    #[serde(deserialize_with = "input_byte_limit")]
    max_bytes: usize,
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    suggestions: Option<Vec<WidgetSuggestion>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct WidgetSuggestion {
    label: String,
    value: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct WidgetListItem {
    #[serde(
        default,
        rename = "attachmentBytes",
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    attachment_bytes: Option<u64>,
    #[serde(
        default,
        rename = "attachmentSha256",
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    attachment_sha256: Option<String>,
    #[serde(
        default,
        rename = "attachmentName",
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    attachment_name: Option<String>,
    id: String,
    #[serde(deserialize_with = "Option::deserialize")]
    text: Option<String>,
    #[serde(
        default,
        deserialize_with = "present_enum_name",
        skip_serializing_if = "Option::is_none"
    )]
    side: Option<MessageSide>,
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    sender: Option<String>,
    #[serde(
        default,
        rename = "senderId",
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    sender_id: Option<String>,
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    time: Option<String>,
    #[serde(
        default,
        rename = "canQuote",
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    can_quote: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    emphasized: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    highlights: Option<Vec<TextRange>>,
    #[serde(
        default,
        rename = "menuAction",
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    menu_action: Option<WidgetAction>,
    #[serde(
        default,
        rename = "quoteAction",
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    quote_action: Option<String>,
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    quote: Option<DisplayedQuote>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DisplayedQuote {
    id: String,
    author: String,
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    text: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct QuoteSelection {
    id: String,
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    range: Option<TextRange>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TextRange {
    start: usize,
    end: usize,
}

fn valid_highlights(ranges: &[TextRange], text: &str) -> bool {
    let length = text.chars().count();
    (1..=16).contains(&ranges.len())
        && ranges
            .iter()
            .zip(std::iter::once(0).chain(ranges.iter().map(|range| range.end)))
            .all(|(range, previous)| {
                previous <= range.start && range.start < range.end && range.end <= length
            })
}

impl QuoteSelection {
    fn valid(&self, view: &WidgetView) -> bool {
        view.items.iter().any(|item| {
            item.can_quote == Some(true)
                && item.id == self.id
                && (self.range.is_none() || item.attachment_bytes.is_none())
                && item
                    .text
                    .as_deref()
                    .is_some_and(|text| self.range.as_ref().is_none_or(|range| range.valid(text)))
        })
    }
}

impl TextRange {
    fn valid(&self, text: &str) -> bool {
        let Some(width) = self.end.checked_sub(self.start).filter(|width| *width > 0) else {
            return false;
        };
        let mut offsets = text
            .char_indices()
            .map(|(offset, _)| offset)
            .chain(std::iter::once(text.len()));
        offsets
            .nth(self.start)
            .zip(offsets.nth(width - 1))
            .is_some_and(|(start, end)| valid_line(&text[start..end], MAX_QUOTE_BYTES))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum WidgetLayout {
    Conversation,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum MessageSide {
    Incoming,
    Outgoing,
}

fn present_value<'de, D: de::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn present_enum_name<'de, D: de::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    enum_name(d).map(Some)
}

fn enum_name<'de, D: de::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    let name = String::deserialize(d)?;
    T::deserialize(de::value::StrDeserializer::new(&name))
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WidgetNavigation {
    id: String,
    label: String,
    empty_text: String,
    #[serde(deserialize_with = "Option::deserialize")]
    selected: Option<String>,
    #[serde(deserialize_with = "ekdys_core::deserialize_objects")]
    items: Vec<NavigationItem>,
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    toolbar_actions: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    header_actions: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    entry_actions: Option<Vec<NavigationEntryAction>>,
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    recent_first: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    pinned: Option<Vec<String>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct NavigationEntryAction {
    id: String,
    label: String,
    items: Vec<String>,
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    destructive: Option<bool>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct NavigationItem {
    id: String,
    label: String,
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    detail: Option<String>,
    #[serde(
        default,
        rename = "accountId",
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    account_id: Option<String>,
    #[serde(
        default,
        rename = "lastMessageAt",
        deserialize_with = "optional_timestamp",
        skip_serializing_if = "Option::is_none"
    )]
    last_message_at: Option<u64>,
    #[serde(
        default,
        rename = "unreadCount",
        deserialize_with = "optional_count",
        skip_serializing_if = "Option::is_none"
    )]
    unread_count: Option<u32>,
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    indicator: Option<NavigationIndicator>,
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    group: Option<bool>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct NavigationIndicator {
    #[serde(deserialize_with = "enum_name")]
    icon: WidgetActionIcon,
    label: String,
}

impl WidgetNavigation {
    fn contains(&self, id: &str) -> bool {
        self.items.iter().any(|item| item.id == id)
    }

    fn valid_targets(&self, ids: &[String]) -> bool {
        (1..=self.items.len()).contains(&ids.len())
            && ids
                .iter()
                .enumerate()
                .all(|(index, id)| !ids[..index].contains(id) && self.contains(id))
    }

    fn entry_action(&self, id: &str) -> Option<&NavigationEntryAction> {
        self.entry_actions
            .as_deref()?
            .iter()
            .find(|action| action.id == id)
    }

    fn valid(&self, view: &WidgetView) -> bool {
        valid_id(&self.id)
            && valid_display_title(&self.label)
            && valid_display_title(&self.empty_text)
            && self.items.len() <= 32
            && !view.actions.iter().any(|action| action.id == self.id)
            && !view.input.as_ref().is_some_and(|input| input.id == self.id)
            && self.toolbar_actions.as_ref().is_none_or(|ids| {
                view.layout.is_some()
                    && ids.len() <= view.actions.len()
                    && ids.iter().enumerate().all(|(index, id)| {
                        !ids[..index].contains(id)
                            && view.actions.iter().any(|action| &action.id == id)
                    })
            })
            && self.header_actions.as_ref().is_none_or(|ids| {
                view.layout.is_some()
                    && (1..=3).contains(&ids.len())
                    && ids.iter().enumerate().all(|(index, id)| {
                        !ids[..index].contains(id)
                            && view.actions.iter().any(|action| &action.id == id)
                            && !self
                                .toolbar_actions
                                .as_ref()
                                .is_some_and(|ids| ids.contains(id))
                    })
            })
            && self
                .recent_first
                .is_none_or(|recent| recent && view.layout.is_some())
            && self
                .pinned
                .as_ref()
                .is_none_or(|ids| self.recent_first == Some(true) && self.valid_targets(ids))
            && self.entry_actions.as_ref().is_none_or(|actions| {
                (view.layout.is_some()
                    || view
                        .dialog
                        .as_ref()
                        .is_some_and(|dialog| dialog.picker.is_none()))
                    && (1..=if view.layout.is_some() { 3 } else { 6 }).contains(&actions.len())
                    && actions.iter().enumerate().all(|(index, action)| {
                        valid_id(&action.id)
                            && valid_display_title(&action.label)
                            && action.id != self.id
                            && !view.actions.iter().any(|other| other.id == action.id)
                            && !view
                                .input
                                .as_ref()
                                .is_some_and(|input| input.id == action.id)
                            && !actions[..index].iter().any(|other| other.id == action.id)
                            && action.destructive != Some(false)
                            && self.valid_targets(&action.items)
                    })
            })
            && self.selected.as_ref().is_none_or(|id| self.contains(id))
            && self.items.iter().enumerate().all(|(index, item)| {
                valid_id(&item.id)
                    && valid_display_title(&item.label)
                    && (view.layout.is_some()
                        || (item.last_message_at.is_none()
                            && item.unread_count.is_none()
                            && item.indicator.is_none()
                            && (item.group.is_none() || view.dialog.is_some())))
                    && item.account_id.as_deref().is_none_or(|id| {
                        item.group != Some(true)
                            && ekdys_core::encoding::parse_user_id(id).is_some()
                    })
                    && item
                        .indicator
                        .as_ref()
                        .is_none_or(|indicator| valid_display_title(&indicator.label))
                    && item.group != Some(false)
                    && item
                        .detail
                        .as_ref()
                        .is_none_or(|text| valid_line(text, 128))
                    && !self.items[..index]
                        .iter()
                        .any(|previous| previous.id == item.id)
            })
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct WidgetBadge {
    #[serde(
        default,
        deserialize_with = "optional_count",
        skip_serializing_if = "Option::is_none"
    )]
    count: Option<u32>,
}

pub(crate) fn present_object<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: de::Deserializer<'de>,
    T: de::DeserializeOwned,
{
    let value = Value::deserialize(d)?;
    if !value.is_object() {
        return Err(de::Error::custom("widget object required"));
    }
    serde_json::from_value(value)
        .map(Some)
        .map_err(de::Error::custom)
}

fn input_byte_limit<'de, D: de::Deserializer<'de>>(d: D) -> Result<usize, D::Error> {
    let value = f64::deserialize(d)?;
    if (1.0..=ekdys_core::MAX_PLUGIN_INPUT_BYTES as f64).contains(&value) && value.fract() == 0.0 {
        Ok(value as usize)
    } else {
        Err(de::Error::custom("invalid widget input limit"))
    }
}

fn optional_count<'de, D: de::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    let value = f64::deserialize(d)?;
    if value.is_finite() && (0.0..=999_999.0).contains(&value) && value.fract() == 0.0 {
        Ok(Some(value as u32))
    } else {
        Err(de::Error::custom("invalid widget count"))
    }
}

fn optional_timestamp<'de, D: de::Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    let value = f64::deserialize(d)?;
    if (1.0..=8_640_000_000_000_000.0).contains(&value) && value.fract() == 0.0 {
        Ok(Some(value as u64))
    } else {
        Err(de::Error::custom("invalid widget timestamp"))
    }
}

pub(crate) fn optional_string<'de, D: de::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct WidgetStatusItem {
    id: String,
    label: String,
    #[serde(
        default,
        deserialize_with = "present_enum_name",
        skip_serializing_if = "Option::is_none"
    )]
    icon: Option<WidgetStatusIcon>,
    #[serde(
        default,
        deserialize_with = "optional_count",
        skip_serializing_if = "Option::is_none"
    )]
    count: Option<u32>,
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    action: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum WidgetStatusIcon {
    People,
    Inbox,
    Sync,
    Upload,
    Download,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct WidgetSetting {
    id: String,
    label: String,
    enabled: bool,
}

fn valid_id(id: &str) -> bool {
    id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && id.len() <= 32
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn valid_line(text: &str, limit: usize) -> bool {
    text.len() <= limit
        && !text
            .trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
            .is_empty()
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum WidgetActionIcon {
    Add,
    PersonAdd,
    GroupAdd,
    Inbox,
    Refresh,
    More,
    Search,
    History,
    Latest,
    Bell,
    BellOff,
    Terminal,
    Tune,
    Key,
    Globe,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WidgetAction {
    #[serde(
        default,
        deserialize_with = "optional_string",
        skip_serializing_if = "Option::is_none"
    )]
    https: Option<String>,
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    destructive: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present_enum_name",
        skip_serializing_if = "Option::is_none"
    )]
    icon: Option<WidgetActionIcon>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "device_operation"
    )]
    device: Option<Capability>,
    id: String,
    label: String,
}

fn device_operation<'de, D: de::Deserializer<'de>>(d: D) -> Result<Option<Capability>, D::Error> {
    let capability = Capability::deserialize(d)?;
    if capability.device_operation() && capability != Capability::HttpsRequest {
        Ok(Some(capability))
    } else {
        Err(de::Error::custom("invalid device operation"))
    }
}

impl WidgetSnapshot {
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        let value = parse_json(text).map_err(|_| INVALID)?;
        if !value
            .pointer("/view/actions")
            .and_then(Value::as_array)
            .is_some_and(|actions| actions.iter().all(Value::is_object))
        {
            return Err(INVALID);
        }
        if value
            .pointer("/view/localizations")
            .is_some_and(|localizations| {
                !localizations
                    .as_object()
                    .is_some_and(|entries| entries.values().all(Value::is_object))
            })
        {
            return Err(INVALID);
        }
        if let Some(view) = value.get("view")
            && view.get("page").is_some()
            && ["layout", "dialog", "navigation", "settings"]
                .iter()
                .any(|key| view.get(key).is_some())
        {
            return Err(INVALID);
        }
        let snapshot: Self = serde_json::from_value(value).map_err(|_| INVALID)?;
        if let Some(page) = &snapshot.view.page
            && (!valid_display_title(&page.title)
                || [&page.detail, &page.notice]
                    .into_iter()
                    .flatten()
                    .any(|text| !valid_display_title(text))
                || [
                    &page.header_action,
                    &page.back_action,
                    &page.composer_action,
                    &page.selected_action,
                ]
                .into_iter()
                .flatten()
                .any(|id| !snapshot.view.actions.iter().any(|a| a.id == *id))
                || page.back_action.is_some() && page.back_action == page.header_action
                || page.composer_action.is_some()
                    && (!matches!(page.page_type, WidgetPageType::Compose)
                        || snapshot.view.input.is_none()
                        || page.composer_action == page.header_action
                        || page.composer_action == page.back_action)
                || matches!(page.page_type, WidgetPageType::Menu)
                    && (page.back_action.is_none() || snapshot.view.input.is_some())
                || page.selected_action.is_some()
                    && (!matches!(page.page_type, WidgetPageType::Menu)
                        || page.selected_action == page.back_action
                        || page.selected_action == page.header_action)
                || page.composer_status.as_ref().is_some_and(|status| {
                    page.composer_action.is_none()
                        || !valid_display_title(&status.label)
                        || status.progress.is_some_and(|progress| progress > 10_000)
                }))
        {
            return Err(INVALID);
        }
        let compose = snapshot
            .view
            .page
            .as_ref()
            .is_some_and(|page| matches!(page.page_type, WidgetPageType::Compose));
        if snapshot.view.text.len() > 4096
            || snapshot
                .view
                .text
                .chars()
                .any(|c| c.is_control() && !(compose && matches!(c, '\n' | '\t')))
            || snapshot.view.actions.len() > 10
            || snapshot.view.settings.len() > 8
            || snapshot.view.status_items.len() > 4
            || snapshot.view.items.len() > MAX_ITEMS
            || snapshot.view.localizations.iter().any(|(language, entry)| {
                !ekdys_core::valid_locale_tag(language)
                    || entry
                        .text
                        .as_deref()
                        .is_some_and(|text| !text.is_empty() && !valid_display_title(text))
                    || [
                        &entry.tray_label,
                        &entry.navigation_label,
                        &entry.navigation_empty_text,
                    ]
                    .into_iter()
                    .flatten()
                    .any(|label| !valid_display_title(label))
                    || entry
                        .labels
                        .iter()
                        .any(|(key, label)| !valid_label_key(key) || !valid_display_title(label))
            })
            || snapshot
                .view
                .tray_label
                .as_deref()
                .is_some_and(|label| !valid_display_title(label))
        {
            return Err(INVALID);
        }
        for (index, action) in snapshot.view.actions.iter().enumerate() {
            if !valid_id(&action.id)
                || !valid_display_title(&action.label)
                || action.https.as_ref().is_some_and(|s| {
                    action.device.is_some() || !valid_line(s, ekdys_core::MAX_HTTPS_ARGUMENT_BYTES)
                })
                || action.destructive == Some(false)
                || snapshot.view.actions[..index]
                    .iter()
                    .any(|other| other.id == action.id)
            {
                return Err(INVALID);
            }
        }
        if snapshot.view.input.as_ref().is_some_and(|input| {
            !valid_id(&input.id)
                || !valid_display_title(&input.label)
                || input
                    .https
                    .as_ref()
                    .is_some_and(|s| !valid_line(s, ekdys_core::MAX_HTTPS_ARGUMENT_BYTES))
                || input.suggestions.as_ref().is_some_and(|options| {
                    options.len() > 16
                        || options.iter().enumerate().any(|(i, s)| {
                            s.value.len() > 64
                                || !valid_display_title(&s.value)
                                || !valid_display_title(&s.label)
                                || options[..i].iter().any(|option| option.value == s.value)
                        })
                })
                || snapshot
                    .view
                    .actions
                    .iter()
                    .any(|action| action.id == input.id)
        }) {
            return Err(INVALID);
        }
        let conversation = snapshot.view.layout.is_some();
        if conversation
            && snapshot.view.navigation.as_ref().is_none_or(|navigation| {
                navigation.selected.is_none() && !snapshot.view.items.is_empty()
            })
        {
            return Err(INVALID);
        }
        let view = &snapshot.view;
        if let Some(media) = &view.media
            && (conversation
                || view.page.is_some()
                || view.dialog.is_some()
                || !ekdys_core::valid_plugin_resource_name(&media.resource)
                || super::media::MediaKind::from_name(&media.resource).is_none())
        {
            return Err(INVALID);
        }
        if view.shortcut_actions.as_ref().is_some_and(|ids| {
            !(1..=4).contains(&ids.len())
                || ids.iter().enumerate().any(|(index, id)| {
                    ids[..index].contains(id)
                        || view.notification_action.as_ref() == Some(id)
                        || !view.actions.iter().any(|action| &action.id == id)
                })
        }) {
            return Err(INVALID);
        }
        if view.attachments.as_ref().is_some_and(|attachments| {
            !conversation
                || view.input.is_none()
                || view
                    .navigation
                    .as_ref()
                    .is_none_or(|navigation| navigation.selected.is_none())
                || attachments.send == attachments.read
                || !valid_display_title(&attachments.label)
                || attachments.formats.len() > 8
                || attachments
                    .formats
                    .iter()
                    .enumerate()
                    .any(|(index, format)| {
                        !(1..=8).contains(&format.len())
                            || attachments.formats[..index].contains(format)
                            || !format
                                .bytes()
                                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
                    })
                || attachments.max_bytes == Some(0)
                || !(1..=MAX_ATTACHMENT_COUNT).contains(&attachments.max_count)
                || [&attachments.send, &attachments.read]
                    .into_iter()
                    .any(|id| {
                        !view.item_action_id_available(id)
                            || view.sync_action.as_ref() == Some(id)
                            || view.items.iter().any(|item| {
                                item.menu_action
                                    .as_ref()
                                    .is_some_and(|action| &action.id == id)
                                    || item.quote_action.as_ref() == Some(id)
                            })
                    })
        }) {
            return Err(INVALID);
        }
        for (index, item) in view.items.iter().enumerate() {
            let text = item.text.as_deref();
            if !valid_id(&item.id)
                || text.map_or(!conversation, |text| {
                    !valid_line(
                        text,
                        if conversation {
                            1024
                        } else {
                            MAX_ITEM_TEXT_BYTES
                        },
                    )
                })
                || (item.attachment_bytes.is_some() != item.attachment_sha256.is_some())
                || item.attachment_name.as_deref().is_some_and(|name| {
                    item.attachment_bytes.is_none()
                        || name.len() > 64
                        || !valid_display_title(name)
                        || name.starts_with('.')
                        || name.trim() != name
                        || name.chars().any(|ch| {
                            matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                        })
                })
                || item
                    .attachment_sha256
                    .as_deref()
                    .is_some_and(|digest| ekdys_core::encoding::parse_hex::<32>(digest).is_none())
                || item
                    .attachment_bytes
                    .is_some_and(|bytes| text.is_none() || view.attachments.is_none() || bytes == 0)
                || (conversation != item.side.is_some())
                || (!conversation && (item.sender.is_some() || item.time.is_some()))
                || item.sender_id.as_ref().is_some_and(|id| {
                    !conversation
                        || item.sender.is_none()
                        || id.len() > 64
                        || !valid_display_title(id)
                })
                || item
                    .emphasized
                    .is_some_and(|v| !v || !conversation || text.is_none())
                || item.highlights.as_ref().is_some_and(|ranges| {
                    !conversation || !text.is_some_and(|text| valid_highlights(ranges, text))
                })
                || item.menu_action.as_ref().is_some_and(|action| {
                    action.device.is_some()
                        || action.https.is_some()
                        || action.icon.is_some()
                        || !conversation
                        || text.is_none()
                        || !valid_display_title(&action.label)
                        || !snapshot.view.item_action_id_available(&action.id)
                })
                || item.quote_action.as_ref().is_some_and(|id| {
                    item.quote.is_none()
                        || !snapshot.view.item_action_id_available(id)
                        || snapshot
                            .view
                            .items
                            .iter()
                            .any(|other| other.menu_action.as_ref().is_some_and(|a| &a.id == id))
                })
                || item.can_quote.is_some_and(|enabled| {
                    !enabled || !conversation || text.is_none() || snapshot.view.input.is_none()
                })
                || item.quote.as_ref().is_some_and(|quote| {
                    !conversation
                        || text.is_none()
                        || quote.id == item.id
                        || !valid_id(&quote.id)
                        || !valid_display_title(&quote.author)
                        || quote.text.as_deref().is_some_and(|text| {
                            !valid_line(text, MAX_QUOTE_BYTES)
                                || snapshot
                                    .view
                                    .items
                                    .iter()
                                    .any(|target| target.id == quote.id && target.text.is_none())
                        })
                })
                || [item.sender.as_deref(), item.time.as_deref()]
                    .into_iter()
                    .flatten()
                    .any(|label| !valid_display_title(label))
                || snapshot.view.items[..index]
                    .iter()
                    .any(|other| other.id == item.id)
            {
                return Err(INVALID);
            }
        }
        if snapshot
            .view
            .navigation
            .as_ref()
            .is_some_and(|navigation| !navigation.valid(&snapshot.view))
        {
            return Err(INVALID);
        }
        if snapshot
            .view
            .dialog
            .as_ref()
            .is_some_and(|dialog| !dialog.valid(&snapshot.view))
        {
            return Err(INVALID);
        }
        if (!snapshot.view.items.is_empty() || snapshot.view.navigation.is_some())
            && serde_json::to_vec(&snapshot.view)
                .map_err(|_| INVALID)?
                .len()
                > MAX_LIST_VIEW_BYTES
        {
            return Err(INVALID);
        }
        for (index, item) in snapshot.view.status_items.iter().enumerate() {
            if !valid_id(&item.id)
                || !valid_display_title(&item.label)
                || (item.count.is_some() && item.icon.is_none())
                || snapshot.view.status_items[..index]
                    .iter()
                    .any(|other| other.id == item.id)
                || item
                    .action
                    .as_ref()
                    .is_some_and(|id| !snapshot.view.actions.iter().any(|action| &action.id == id))
            {
                return Err(INVALID);
            }
        }
        let view = &snapshot.view;
        if view.notification_action.as_ref().is_some_and(|id| {
            !matches!(view.layout, Some(WidgetLayout::Conversation))
                || view.sync_action.is_none()
                || !view.actions.iter().any(|action| {
                    &action.id == id && action.device == Some(Capability::NotificationShow)
                })
                || view.navigation.as_ref().is_some_and(|navigation| {
                    navigation
                        .toolbar_actions
                        .as_ref()
                        .is_some_and(|ids| ids.contains(id))
                        || navigation
                            .header_actions
                            .as_ref()
                            .is_some_and(|ids| ids.contains(id))
                })
                || view
                    .status_items
                    .iter()
                    .any(|item| item.action.as_ref() == Some(id))
        }) {
            return Err(INVALID);
        }
        if view.sync_action.as_deref().is_some_and(|id| {
            !view.item_action_id_available(id)
                || view.items.iter().any(|item| {
                    item.menu_action
                        .as_ref()
                        .is_some_and(|action| action.id == id)
                        || item.quote_action.as_deref() == Some(id)
                })
        }) {
            return Err(INVALID);
        }
        for (index, setting) in view.settings.iter().enumerate() {
            let id = &setting.id;
            if !valid_id(id)
                || !valid_display_title(&setting.label)
                || view.settings[..index].iter().any(|item| &item.id == id)
                || view.actions.iter().any(|action| &action.id == id)
                || view.input.as_ref().is_some_and(|input| &input.id == id)
                || view.navigation.as_ref().is_some_and(|navigation| {
                    &navigation.id == id || navigation.entry_action(id).is_some()
                })
            {
                return Err(INVALID);
            }
        }
        Ok(snapshot)
    }

    pub fn state(&self) -> &Value {
        &self.state
    }
    pub fn view(&self) -> &WidgetView {
        &self.view
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WidgetAttachments {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    page_transfer: bool,
    send: String,
    read: String,
    label: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    max_bytes: Option<u64>,
    max_count: usize,
    formats: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct WidgetMedia {
    resource: String,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    bytes: Option<usize>,
}

impl WidgetView {
    pub(crate) fn media_resource(&self) -> Option<&str> {
        self.media.as_ref().map(|media| media.resource.as_str())
    }

    // Resolve before committing state, so a missing file cannot advance the
    // session to a revision the client has never seen.
    fn bind_resources(&mut self, host: &Host, plugin: &str) -> Result<(), &'static str> {
        if let Some(media) = &mut self.media {
            media.bytes = Some(
                host.resource_size(plugin, &media.resource)
                    .ok_or("package_resources_missing")?,
            );
        }
        Ok(())
    }

    fn attachment_part_length(&self, value: &str) -> Option<usize> {
        let (id, index) = value.split_once(':')?;
        let (index, parts) = if let Some(start) = index.strip_suffix(":page") {
            if !self.attachments.as_ref()?.page_transfer {
                return None;
            }
            (start, ATTACHMENT_PAGE_PARTS)
        } else {
            (index, 1)
        };
        let part = index.parse::<u64>().ok()?;
        if part.to_string() != index || !part.is_multiple_of(parts) {
            return None;
        }
        let part_bytes = ATTACHMENT_PART_BYTES as u64;
        let size = self
            .items
            .iter()
            .find(|item| item.id == id)?
            .attachment_bytes?;
        let remaining = size.checked_sub(part.checked_mul(part_bytes)?)?;
        (remaining != 0).then_some((part_bytes * parts).min(remaining) as usize)
    }

    pub(crate) fn attachment_action(&self, id: &str) -> bool {
        self.attachments
            .as_ref()
            .is_some_and(|attachments| attachments.send == id || attachments.read == id)
    }

    fn item_action_id_available(&self, id: &str) -> bool {
        valid_id(id)
            && !self.actions.iter().any(|action| action.id == id)
            && !self.settings.iter().any(|setting| setting.id == id)
            && !self.input.as_ref().is_some_and(|input| input.id == id)
            && !self
                .navigation
                .as_ref()
                .is_some_and(|nav| nav.id == id || nav.entry_action(id).is_some())
    }

    pub(crate) fn https_argument(&self, id: &str) -> Option<&str> {
        self.actions
            .iter()
            .find(|action| action.id == id)
            .and_then(|action| action.https.as_deref())
            .or_else(|| {
                self.input
                    .as_ref()
                    .filter(|input| input.id == id)
                    .and_then(|input| input.https.as_deref())
            })
    }

    pub fn text(&self) -> &str {
        &self.text
    }
    pub(crate) fn background_action(&self, id: &str) -> bool {
        self.sync_action.as_deref() == Some(id) || self.notification_action.as_deref() == Some(id)
    }

    pub fn actions(&self) -> &[WidgetAction] {
        &self.actions
    }
}

impl WidgetAction {
    pub(crate) fn device(&self) -> Option<Capability> {
        self.device
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn label(&self) -> &str {
        &self.label
    }
}

impl fmt::Debug for WidgetSnapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WidgetSnapshot")
            .field("text_bytes", &self.view.text.len())
            .field("actions", &self.view.actions.len())
            .finish_non_exhaustive()
    }
}

pub struct WidgetSession {
    plugin: String,
    mount_ticket: CallTicket,
    identity: Arc<()>,
    revision: u64,
    snapshot: WidgetSnapshot,
}

/// Opaque and consumed on dispatch, including failed dispatches.
pub struct WidgetActionTicket {
    pub(crate) device_result: Option<Value>,
    permit: CallTicket,
    identity: Arc<()>,
    revision: u64,
    action: String,
    value: Option<String>,
    quote: Option<QuoteSelection>,
}

#[derive(Debug, PartialEq)]
pub enum WidgetActionResult {
    View,
    AttachmentPart(zeroize::Zeroizing<String>),
    AttachmentStaged,
}

impl fmt::Debug for WidgetSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WidgetSession")
            .field("revision", &self.revision)
            .field("snapshot", &self.snapshot)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for WidgetActionTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WidgetActionTicket")
            .field("revision", &self.revision)
            .field("action_bytes", &self.action.len())
            .finish_non_exhaustive()
    }
}

#[derive(Serialize)]
struct Event<'a> {
    #[serde(rename = "deviceResult", skip_serializing_if = "Option::is_none")]
    device_result: Option<&'a Value>,
    action: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    quote: Option<&'a QuoteSelection>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WidgetInput<'a> {
    widget_version: u8,
    state: &'a Value,
    event: Option<Event<'a>>,
    granted: Vec<Capability>,
}

fn widget_input(
    host: &Host,
    plugin: &str,
    state: &Value,
    action: Option<&WidgetActionTicket>,
) -> Result<String, CallError> {
    let mut granted = host.granted_capabilities(plugin).map_err(|e| e.code())?;
    granted.retain(|capability| capability.client_only());
    let input = serde_json::to_string(&WidgetInput {
        widget_version: 1,
        state,
        event: action.map(|action| Event {
            device_result: action.device_result.as_ref(),
            action: &action.action,
            value: action.value.as_deref(),
            quote: action.quote.as_ref(),
        }),
        granted,
    })
    .map_err(|_| "widget_input_invalid")?;
    if input.len() > MAX_JSON_BYTES {
        return Err("widget_input_too_large".into());
    }
    Ok(input)
}

impl WidgetSession {
    /// `evaluate` executes and authorizes the existing echo action, returning its payload JSON.
    pub fn mount(
        host: &Host,
        plugin_id: &str,
        evaluate: impl FnOnce(&str) -> Result<String, CallError>,
    ) -> Result<Self, CallError> {
        Self::mount_with_state(host, plugin_id, None, evaluate)
    }

    pub(crate) fn mount_with_state(
        host: &Host,
        plugin_id: &str,
        state: Option<&Value>,
        evaluate: impl FnOnce(&str) -> Result<String, CallError>,
    ) -> Result<Self, CallError> {
        let mount_ticket = host
            .begin_call(plugin_id, Capability::Echo)
            .map_err(|e| e.code())?;
        let input = widget_input(host, plugin_id, state.unwrap_or(&Value::Null), None)?;
        let mut snapshot = WidgetSnapshot::parse(&evaluate(&input)?)?;
        snapshot.view.bind_resources(host, plugin_id)?;
        if state.is_some_and(|old| old != snapshot.state()) {
            return Err("widget_redraw_state_changed".into());
        }
        host.validate_call(plugin_id, &mount_ticket, Capability::Echo)
            .map_err(|e| e.code())?;
        Ok(Self {
            plugin: plugin_id.into(),
            mount_ticket,
            identity: Arc::new(()),
            revision: 1,
            snapshot,
        })
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn renew_authorization(&mut self, host: &Host) -> Result<(), CallError> {
        self.mount_ticket = host
            .begin_call(&self.plugin, Capability::Echo)
            .map_err(|error| error.code())?;
        Ok(())
    }
    /// Authorize a new read without copying the accepted state or view.
    /// The shared borrow prevents mutable control changes while it is in use;
    /// authorization is checked at acquisition, not continuously during the borrow.
    /// Already delivered content cannot be recalled after expiry or revocation.
    ///
    /// ```compile_fail,E0502
    /// use ekdys_core::Host;
    /// use ekdys_cli::host::widget::WidgetSession;
    ///
    /// fn render_then_disable(host: &mut Host, session: &WidgetSession, id: &str) {
    ///     let snapshot = session.snapshot(host).unwrap();
    ///     host.disable(id).unwrap();
    ///     let _ = snapshot.view().text();
    /// }
    /// ```
    pub fn snapshot<'a>(&'a self, host: &'a Host) -> Result<&'a WidgetSnapshot, &'static str> {
        self.validate_session(host)?;
        Ok(&self.snapshot)
    }

    fn validate_session(&self, host: &Host) -> Result<(), &'static str> {
        host.validate_call(&self.plugin, &self.mount_ticket, Capability::Echo)
            .map_err(|e| e.code())
    }

    pub fn action(
        &self,
        host: &Host,
        observed_revision: u64,
        id: &str,
    ) -> Result<WidgetActionTicket, &'static str> {
        self.prepare_action(host, observed_revision, id, None, None)
    }

    pub fn submit(
        &self,
        host: &Host,
        observed_revision: u64,
        id: &str,
        value: String,
    ) -> Result<WidgetActionTicket, &'static str> {
        self.submit_with_quote(host, observed_revision, id, value, None)
    }

    pub(crate) fn submit_with_quote(
        &self,
        host: &Host,
        observed_revision: u64,
        id: &str,
        value: String,
        quote: Option<QuoteSelection>,
    ) -> Result<WidgetActionTicket, &'static str> {
        self.prepare_action(host, observed_revision, id, Some(value), quote)
    }

    fn prepare_action(
        &self,
        host: &Host,
        observed_revision: u64,
        id: &str,
        value: Option<String>,
        quote: Option<QuoteSelection>,
    ) -> Result<WidgetActionTicket, &'static str> {
        self.validate_session(host)?;
        if observed_revision != self.revision {
            return Err(STALE);
        }
        let view = &self.snapshot.view;
        if quote.as_ref().is_some_and(|selection| {
            view.input.as_ref().is_none_or(|input| input.id != id) || !selection.valid(view)
        }) {
            return Err("widget_quote_invalid");
        }
        if let Some(text) = &value {
            if view.attachment_action(id) {
                let attachments = view
                    .attachments
                    .as_ref()
                    .expect("matched attachment action");
                let maximum = if attachments.page_transfer && id == attachments.send {
                    ekdys_core::MAX_ATTACHMENT_INPUT_BYTES
                } else {
                    ekdys_core::MAX_PLUGIN_INPUT_BYTES
                };
                if !valid_line(text, maximum) {
                    return Err("widget_input_invalid");
                }
                if id == attachments.read && view.attachment_part_length(text).is_none() {
                    return Err("widget_item_unknown");
                }
            } else if let Some(navigation) = view
                .navigation
                .as_ref()
                .filter(|navigation| navigation.id == id)
            {
                if !navigation.contains(text) {
                    return Err("widget_navigation_unknown");
                }
            } else if let Some(action) = view
                .navigation
                .as_ref()
                .and_then(|navigation| navigation.entry_action(id))
            {
                if !action.items.contains(text) {
                    return Err("widget_navigation_unknown");
                }
            } else if view.items.iter().any(|item| {
                item.menu_action.as_ref().is_some_and(|a| a.id == id)
                    || item.quote_action.as_deref() == Some(id)
            }) {
                if !view.items.iter().any(|item| {
                    item.id == *text
                        && (item.menu_action.as_ref().is_some_and(|a| a.id == id)
                            || item.quote_action.as_deref() == Some(id))
                }) {
                    return Err("widget_item_unknown");
                }
            } else if view.settings.iter().any(|setting| setting.id == id) {
                if !matches!(text.as_str(), "true" | "false") {
                    return Err("widget_setting_invalid");
                }
            } else {
                let input = view
                    .input
                    .as_ref()
                    .filter(|input| input.id == id)
                    .ok_or("widget_input_unknown")?;
                if view
                    .dialog
                    .as_ref()
                    .is_some_and(|dialog| dialog.blocked == Some(true))
                {
                    return Err("widget_input_blocked");
                }
                if !valid_line(text, input.max_bytes) {
                    return Err("widget_input_invalid");
                }
            }
        } else if view.sync_action.as_deref() != Some(id)
            && !view.actions.iter().any(|action| action.id == id)
        {
            return Err("widget_action_unknown");
        }
        Ok(WidgetActionTicket {
            device_result: None,
            permit: host
                .begin_call(&self.plugin, Capability::Echo)
                .map_err(|e| e.code())?,
            identity: Arc::clone(&self.identity),
            revision: self.revision,
            action: id.into(),
            value,
            quote,
        })
    }

    pub fn dispatch(
        &mut self,
        host: &Host,
        action: WidgetActionTicket,
        evaluate: impl FnOnce(&str) -> Result<String, CallError>,
    ) -> Result<WidgetActionResult, CallError> {
        self.validate_session(host)?;
        if !Arc::ptr_eq(&self.identity, &action.identity) || self.revision != action.revision {
            return Err(STALE.into());
        }
        let revision = self
            .revision
            .checked_add(1)
            .filter(|n| *n <= MAX_REVISION)
            .ok_or("widget_revision_exhausted")?;
        let input = widget_input(host, &self.plugin, &self.snapshot.state, Some(&action))?;
        let output = evaluate(&input)?;
        let view = &self.snapshot.view;
        let attachment_read = view
            .attachments
            .as_ref()
            .is_some_and(|attachments| attachments.read == action.action);
        if view
            .attachments
            .as_ref()
            .is_some_and(|options| options.send == action.action)
            && output.len() <= 128
            && parse_json(&output)
                .is_ok_and(|raw| raw == serde_json::json!({"attachmentStaged":true}))
        {
            self.validate_session(host)?;
            host.finish_call(&self.plugin, action.permit, Capability::Echo)
                .map_err(|e| e.code())?;
            return Ok(WidgetActionResult::AttachmentStaged);
        }
        if attachment_read
            && let Ok(raw) = parse_json(&output)
            && let Some(part) = raw.get("attachmentPart")
        {
            let expected = action
                .value
                .as_deref()
                .and_then(|value| view.attachment_part_length(value))
                .ok_or("widget_item_unknown")?;
            let part = part
                .as_str()
                .filter(|part| {
                    raw.as_object().is_some_and(|fields| fields.len() == 1)
                        && part.len() == data_encoding::BASE64.encode_len(expected)
                        && data_encoding::BASE64
                            .decode(part.as_bytes())
                            .is_ok_and(|bytes| zeroize::Zeroizing::new(bytes).len() == expected)
                })
                .ok_or(INVALID)?;
            self.validate_session(host)?;
            host.finish_call(&self.plugin, action.permit, Capability::Echo)
                .map_err(|e| e.code())?;
            return Ok(WidgetActionResult::AttachmentPart(zeroize::Zeroizing::new(
                part.to_owned(),
            )));
        }
        let mut snapshot = WidgetSnapshot::parse(&output).map_err(|error| {
            let rejected = parse_json(&output).ok();
            match rejected
                .as_ref()
                .and_then(Value::as_object)
                .filter(|fields| fields.len() == 1)
                .and_then(|fields| fields.get("actionRejected"))
            {
                Some(Value::Bool(true)) => "widget_action_declined",
                Some(Value::String(code)) if code == "file_transfer_too_large" => {
                    "file_transfer_too_large"
                }
                _ => error,
            }
        })?;
        snapshot.view.bind_resources(host, &self.plugin)?;
        self.validate_session(host)?;
        host.finish_call(&self.plugin, action.permit, Capability::Echo)
            .map_err(|e| e.code())?;
        self.snapshot = snapshot;
        self.revision = revision;
        Ok(WidgetActionResult::View)
    }
}

#[cfg(test)]
mod tests;
