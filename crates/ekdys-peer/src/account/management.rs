//! Fixed administrator commands on the selected server. No shell, paths or transferable roles.
use super::{
    announcement,
    password::{self, UserSelection},
    registration,
};
use crate::Conversation;
use ekdys_core::{
    JsonObject,
    encoding::{parse_hex, parse_user_id},
};
use ring::{
    digest::{Context, SHA256},
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

mod runtime;
pub use runtime::{RuntimePolicy, RuntimePolicyAction};

pub const SCOPE: &str = "dev.ekdys.account-management";
pub const PASSWORD_SCOPE: &str = "dev.ekdys.account-management-password";
pub const MAX_BYTES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    Status,
    Logs(LogPage),
    ReviewLogCleanup(LogFilter),
    ClearLogs(LogCleanup),
    CheckNativeUpdate,
    ApplyNativeUpdate(NativeUpdateSelection),
    Start,
    SelectPlan([u8; 32]),
    PublishPackages([u8; 32]),
    PublishConfiguration([u8; 32]),
    Stop,
    Restart,
    StartApplication,
    StopApplication,
    StartExtension,
    StopExtension,
    ApproveApplication,
    ApproveRecordRead,
    ApproveRecordWrite,
    ApproveStorageRead,
    ApproveStorageWrite,
    ApproveMedia,
    ApproveExtensionSubscribe,
    ApproveExtensionRead,
    ApproveExtensionInvoke,
    RevokeApplication,
    RevokeRecordRead,
    RevokeRecordWrite,
    RevokeStorageRead,
    RevokeStorageWrite,
    RevokeMedia,
    RevokeExtensionSubscribe,
    RevokeExtensionRead,
    RevokeExtensionInvoke,
    LockAuthorization,
    UnlockAuthorization,
    OpenStorage,
    Announcement(announcement::Change),
    Maintenance(Maintenance),
    Participant(Participant),
    Registration(registration::Change),
    Users(UserPage),
    UserDetails { user: String },
    FileTransferPolicy(FileTransferPolicy),
    RuntimePolicy(RuntimePolicyAction),
    NetworkPolicy(crate::admission::Change),
    ProfileModeration(ProfileModeration),
    Plugin(PluginCommand),
    PluginLogo(PluginTarget),
    ReviewPlugin(PluginTarget),
    ConfigurePlugin(PluginConfiguration),
    PluginStorage(PluginStorage),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeUpdateSelection {
    pub current: String,
    pub candidate: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PluginRole {
    Application,
    Extension,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginTarget {
    pub role: PluginRole,
    pub sha256: String,
    pub generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginConfiguration {
    pub target: PluginTarget,
    pub review: String,
    /// None stops the plugin. A list explicitly selects its desired permissions.
    #[serde(deserialize_with = "Option::deserialize")]
    pub permissions: Option<Vec<ekdys_core::Capability>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginStorage {
    pub target: PluginTarget,
    pub operation: PluginStorageOperation,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PluginStorageOperation {
    Inspect,
    ClearCache,
    DeleteData,
}

/// A participant selects the installed client digest. Its subject, application and input
/// are resolved by the authenticated deployment; none can be supplied by the plugin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "lowercase", deny_unknown_fields)]
pub enum Participant {
    Check,
    Presence {
        platform: Option<super::presence::Platform>,
        #[serde(
            rename = "connectionStatus",
            default,
            skip_serializing_if = "std::ops::Not::not"
        )]
        connection_status: bool,
    },
    Connection {
        request: super::presence::ConnectionRequest,
    },
    Open {
        package: String,
        background: bool,
    },
    Call {
        package: String,
        generation: u64,
        value: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        attachment: bool,
    },
}

/// A maintenance authorization selects one lifecycle action or one signed package publication.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MaintenanceAction {
    Start,
    Stop,
    Restart,
    PublishPackages([u8; 32]),
}

impl From<MaintenanceAction> for Action {
    fn from(value: MaintenanceAction) -> Self {
        match value {
            MaintenanceAction::Start => Self::Start,
            MaintenanceAction::Stop => Self::Stop,
            MaintenanceAction::Restart => Self::Restart,
            MaintenanceAction::PublishPackages(hash) => Self::PublishPackages(hash),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "lowercase", deny_unknown_fields)]
pub enum Maintenance {
    List,
    Cancel {
        id: String,
    },
    Save {
        #[serde(deserialize_with = "Option::deserialize")]
        previous: Option<String>,
        generation: u64,
        action: MaintenanceAction,
        notice: announcement::Change,
    },
}
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogPage {
    #[serde(deserialize_with = "Option::deserialize")]
    pub before: Option<std::num::NonZeroU64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub revision: Option<u64>,
    pub filter: LogFilter,
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogFilter {
    #[serde(deserialize_with = "Option::deserialize")]
    pub level: Option<LogLevel>,
    pub query: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub from: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub until: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogCleanup {
    pub filter: LogFilter,
    pub review: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

pub const USER_PAGE_SIZE: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserPage {
    pub after: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
}

/// Review requests bind every preview and decision to one submission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ProfileModeration {
    Policy,
    Pending,
    Configure {
        scope: String,
        revision: u32,
        avatar_review: bool,
        nickname_filter: bool,
        words: Vec<String>,
    },
    Queue {
        after: Option<String>,
    },
    Preview {
        user: String,
        submission: String,
        offset: usize,
    },
    Decide {
        user: String,
        submission: String,
        approve: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "lowercase", deny_unknown_fields)]
pub enum FileTransferPolicy {
    Read,
    Set {
        scope: String,
        revision: u32,
        enabled: bool,
        #[serde(rename = "maxBytes")]
        max_bytes: String,
    },
}

pub fn file_transfer_bytes(value: &str) -> Option<u64> {
    value
        .parse::<u64>()
        .ok()
        .filter(|n| *n > 0 && n.to_string() == value)
}

pub const AVATAR_REVIEW_CHUNK: usize = 2688;
pub fn valid_nickname_words(words: &[String]) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    words.len() <= 32
        && words.iter().all(|word| {
            let folded = super::profile::folded_nickname(word);
            !folded.is_empty()
                && word.len() <= 48
                && !word.ends_with(' ')
                && !word.starts_with(' ')
                && super::profile::valid_nickname(&format!("x{word}"))
                && !word.chars().any(char::is_control)
                && seen.insert(folded)
        })
}

impl ProfileModeration {
    fn validate(&self) -> Result<(), &'static str> {
        let valid = match self {
            Self::Policy | Self::Pending => true,
            Self::Configure { scope, words, .. } => {
                parse_hex::<32>(scope).is_some() && valid_nickname_words(words)
            }
            Self::Queue { after } => after
                .as_deref()
                .is_none_or(|id| parse_user_id(id).is_some()),
            Self::Preview {
                user, submission, ..
            }
            | Self::Decide {
                user, submission, ..
            } => parse_user_id(user).is_some() && parse_hex::<16>(submission).is_some(),
        };
        let offset_valid = !matches!(self, Self::Preview { offset, .. } if *offset >= super::avatar::MAX_BYTES || !offset.is_multiple_of(AVATAR_REVIEW_CHUNK));
        (valid && offset_valid)
            .then_some(())
            .ok_or("profile_moderation_invalid")
    }
}

pub fn valid_user_query(query: &str) -> bool {
    !query.is_empty() && query.len() <= 254 && query.bytes().all(|byte| byte.is_ascii_graphic())
}

/// A single application command carried through the private control stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginCommand {
    pub plugin: String,
    pub value: String,
}

impl PluginCommand {
    pub fn control_line(&self, operator: Option<&str>) -> Result<Zeroizing<String>, &'static str> {
        if operator.is_some_and(|id| parse_user_id(id).is_none())
            || self.plugin.is_empty()
            || self.plugin.len() > 64
            || !self
                .plugin
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-_".contains(&b))
            || self.value.len() > 176
            || self.value.chars().any(char::is_control)
            || !ekdys_core::parse_json(&self.value).is_ok_and(|value| value.is_object())
        {
            return Err("management_plugin_command_invalid");
        }
        let header = operator
            .map(|id| format!("plugin-operator {id}\n"))
            .unwrap_or_default();
        Ok(Zeroizing::new(format!(
            "{header}plugin-admin {} {}\n",
            self.plugin, self.value
        )))
    }
}

impl Action {
    pub fn changes_state(&self) -> bool {
        !matches!(
            self,
            Self::Status
                | Self::Logs(_)
                | Self::ReviewLogCleanup(_)
                | Self::CheckNativeUpdate
                | Self::PluginLogo(_)
                | Self::ReviewPlugin(_)
                | Self::PluginStorage(PluginStorage {
                    operation: PluginStorageOperation::Inspect,
                    ..
                })
                | Self::Participant(
                    Participant::Check
                        | Participant::Presence { .. }
                        | Participant::Connection {
                            request: super::presence::ConnectionRequest::Status,
                        }
                        | Participant::Open { .. }
                )
                | Self::Maintenance(Maintenance::List)
                | Self::Announcement(announcement::Change::List)
                | Self::Registration(
                    registration::Change::List { .. }
                        | registration::Change::GetPolicy
                        | registration::Change::GetMailDomains
                        | registration::Change::GetPendingCount
                        | registration::Change::GetMailTemplate
                        | registration::Change::GetMailSender
                )
                | Self::Users(_)
                | Self::UserDetails { .. }
                | Self::NetworkPolicy(crate::admission::Change::Read)
                | Self::FileTransferPolicy(FileTransferPolicy::Read)
                | Self::RuntimePolicy(RuntimePolicyAction::Read {})
                | Self::ProfileModeration(
                    ProfileModeration::Policy
                        | ProfileModeration::Pending
                        | ProfileModeration::Queue { .. }
                        | ProfileModeration::Preview { .. }
                )
        )
    }
    /// Read payload-bearing tags directly so diagnostics never serialize request contents.
    pub fn name(&self) -> String {
        let name = match self {
            Self::Status => "status",
            Self::Logs(_) => "logs",
            Self::ReviewLogCleanup(_) => "review-log-cleanup",
            Self::ClearLogs(_) => "clear-logs",
            Self::ApplyNativeUpdate(_) => "apply-native-update",
            Self::SelectPlan(_) => "select-plan",
            Self::PublishPackages(_) => "publish-packages",
            Self::PublishConfiguration(_) => "publish-configuration",
            Self::ProfileModeration(_) => "profile-moderation",
            Self::Announcement(_) => "announcement",
            Self::Registration(_) => "registration",
            Self::Maintenance(_) => "maintenance",
            Self::Participant(_) => "participant",
            Self::Users(_) => "users",
            Self::UserDetails { .. } => "user-details",
            Self::NetworkPolicy(_) => "network-policy",
            Self::FileTransferPolicy(_) => "file-transfer-policy",
            Self::RuntimePolicy(_) => "runtime-policy",
            Self::Plugin(_) => "plugin",
            Self::PluginLogo(_) => "plugin-logo",
            Self::ReviewPlugin(_) => "review-plugin",
            Self::ConfigurePlugin(_) => "configure-plugin",
            Self::PluginStorage(_) => "plugin-storage",
            _ => {
                return match serde_json::to_value(self).expect("unit action") {
                    serde_json::Value::String(name) => name,
                    _ => unreachable!("expected a unit action"),
                };
            }
        };
        name.to_owned()
    }
    pub fn command(&self) -> Option<&'static str> {
        match self {
            Self::StartApplication => Some("start app"),
            Self::StopApplication => Some("stop app"),
            Self::StartExtension => Some("start extension"),
            Self::StopExtension => Some("stop extension"),
            Self::ApproveApplication => Some("approve app"),
            Self::ApproveRecordRead => Some("approve record read"),
            Self::ApproveRecordWrite => Some("approve record write"),
            Self::ApproveStorageRead => Some("approve storage read"),
            Self::ApproveStorageWrite => Some("approve storage write"),
            Self::ApproveMedia => Some("approve media"),
            Self::ApproveExtensionSubscribe => Some("approve extension subscribe"),
            Self::ApproveExtensionRead => Some("approve extension read"),
            Self::ApproveExtensionInvoke => Some("approve extension invoke"),
            Self::RevokeApplication => Some("revoke app"),
            Self::RevokeRecordRead => Some("revoke record read"),
            Self::RevokeRecordWrite => Some("revoke record write"),
            Self::RevokeStorageRead => Some("revoke storage read"),
            Self::RevokeStorageWrite => Some("revoke storage write"),
            Self::RevokeMedia => Some("revoke media"),
            Self::RevokeExtensionSubscribe => Some("revoke subscribe"),
            Self::RevokeExtensionRead => Some("revoke read"),
            Self::RevokeExtensionInvoke => Some("revoke invoke"),
            Self::LockAuthorization => Some("lock authorization"),
            Self::UnlockAuthorization => Some("unlock authorization"),
            Self::Status
            | Self::Logs(_)
            | Self::ReviewLogCleanup(_)
            | Self::ClearLogs(_)
            | Self::CheckNativeUpdate
            | Self::ApplyNativeUpdate(_)
            | Self::Start
            | Self::Stop
            | Self::Restart
            | Self::SelectPlan(_)
            | Self::PublishPackages(_)
            | Self::PublishConfiguration(_)
            | Self::OpenStorage
            | Self::Announcement(_)
            | Self::Maintenance(_)
            | Self::Participant(_)
            | Self::Registration(_)
            | Self::Users(_)
            | Self::UserDetails { .. }
            | Self::NetworkPolicy(_)
            | Self::FileTransferPolicy(_)
            | Self::RuntimePolicy(_)
            | Self::ProfileModeration(_)
            | Self::PluginLogo(_)
            | Self::ReviewPlugin(_)
            | Self::ConfigurePlugin(_)
            | Self::PluginStorage(_)
            | Self::Plugin(_) => None,
        }
    }
}

fn validate_action(action: &Action) -> Result<(), &'static str> {
    let target = match action {
        Action::ClearLogs(LogCleanup { review, .. }) if parse_hex::<32>(review).is_none() => {
            return Err("management_log_review_invalid");
        }
        Action::ClearLogs(LogCleanup { filter, .. })
        | Action::ReviewLogCleanup(filter)
        | Action::Logs(LogPage { filter, .. }) => {
            if filter
                .from
                .zip(filter.until)
                .is_some_and(|(start, end)| start >= end)
            {
                return Err("management_log_range_invalid");
            }
            None
        }
        Action::ReviewPlugin(target) | Action::PluginLogo(target) => Some(target),
        Action::PluginStorage(storage) => {
            let valid_revision = storage.revision.as_deref().is_some_and(|revision| {
                revision
                    .parse::<u64>()
                    .is_ok_and(|value| value > 0 && value.to_string() == revision)
            });
            if if storage.operation == PluginStorageOperation::DeleteData {
                !valid_revision
            } else {
                storage.revision.is_some()
            } {
                return Err("management_plugin_selection_invalid");
            }
            Some(&storage.target)
        }
        Action::ConfigurePlugin(change) => {
            if parse_hex::<32>(&change.review).is_none()
                || change.permissions.as_ref().is_some_and(|caps| {
                    caps.len() > 8
                        || caps
                            .iter()
                            .enumerate()
                            .any(|(i, cap)| caps[..i].contains(cap))
                })
            {
                return Err("management_plugin_selection_invalid");
            }
            Some(&change.target)
        }
        _ => None,
    };
    if target
        .is_some_and(|target| target.generation == 0 || parse_hex::<32>(&target.sha256).is_none())
    {
        return Err("management_plugin_selection_invalid");
    }
    match action {
        Action::ApplyNativeUpdate(selection)
            if parse_hex::<32>(&selection.current).is_none()
                || parse_hex::<32>(&selection.candidate).is_none()
                || selection.current == selection.candidate =>
        {
            Err("management_native_selection_invalid")
        }
        Action::Plugin(command) => command.control_line(None).map(|_| ()),
        Action::Participant(request) => {
            let package = match request {
                Participant::Check | Participant::Presence { .. } => return Ok(()),
                Participant::Connection { request } => return request.validate(),
                Participant::Open { package, .. } => package,
                Participant::Call {
                    package,
                    generation,
                    value,
                    attachment,
                } => {
                    if *generation == 0 {
                        return Err("account_plugin_protocol");
                    }
                    super::plugins::validate_call(value, *attachment)?;
                    package
                }
            };
            parse_hex::<32>(package)
                .filter(|hash| *hash != [0; 32])
                .map(|_| ())
                .ok_or("account_plugin_protocol")
        }
        Action::Announcement(change) => change.validate(),
        Action::Maintenance(command) => match command {
            Maintenance::List => Ok(()),
            Maintenance::Cancel { id } if announcement::valid_id(id) => Ok(()),
            Maintenance::Save {
                previous,
                notice:
                    notice @ announcement::Change::Create {
                        trigger: announcement::Trigger::Immediate | announcement::Trigger::Scheduled,
                        ..
                    },
                ..
            } if previous.as_deref().is_none_or(announcement::valid_id) => notice.validate(),
            _ => Err("maintenance_invalid"),
        },
        Action::Registration(change) => change.validate(),
        Action::NetworkPolicy(crate::admission::Change::Set { scope, rules, .. }) => {
            parse_hex::<32>(scope).ok_or("network_policy_invalid")?;
            rules.validate()
        }
        Action::FileTransferPolicy(FileTransferPolicy::Set {
            scope, max_bytes, ..
        }) => {
            parse_hex::<32>(scope).ok_or("file_transfer_limit_invalid")?;
            file_transfer_bytes(max_bytes)
                .map(|_| ())
                .ok_or("file_transfer_limit_invalid")
        }
        Action::RuntimePolicy(RuntimePolicyAction::Set { scope, limits, .. }) => {
            parse_hex::<32>(scope).ok_or("runtime_policy_invalid")?;
            limits.validate()
        }
        Action::UserDetails { user } if parse_user_id(user).is_none() => {
            Err("account_management_user_invalid")
        }
        Action::ProfileModeration(change) => change.validate(),
        Action::Users(page)
            if page
                .query
                .as_deref()
                .is_some_and(|query| !valid_user_query(query)) =>
        {
            Err("account_management_user_query_invalid")
        }
        Action::Users(page)
            if page
                .after
                .as_deref()
                .is_some_and(|id| parse_user_id(id).is_none()) =>
        {
            Err("account_management_user_cursor_invalid")
        }
        _ => Ok(()),
    }
}

/// Domain-separated application credential. The parent ticket is never sent on this path.
pub fn participant_key(parent: &[u8; 32]) -> Zeroizing<[u8; 32]> {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, parent);
    let tag = ring::hmac::sign(&key, b"Ekdys account participant\0\x01");
    Zeroizing::new(tag.as_ref().try_into().expect("HMAC-SHA256"))
}

/// Exact locally supplied plan bytes, independently selected by the administrator.
pub fn plan_hash(bytes: &[u8]) -> [u8; 32] {
    let mut context = ring::digest::Context::new(&SHA256);
    context.update(b"Ekdys service management plan\0\x01");
    context.update(bytes);
    context.finish().as_ref().try_into().expect("SHA256")
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    #[serde(deserialize_with = "one")]
    version: u8,
    pub action: Action,
    nonce: [u8; 32],
}
fn one<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    match u8::deserialize(d)? {
        1 => Ok(1),
        _ => Err(serde::de::Error::custom("unsupported version")),
    }
}
impl Request {
    pub fn new(action: Action) -> Result<Self, &'static str> {
        validate_action(&action)?;
        let mut nonce = [0; 32];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| "peer_management_unavailable")?;
        Ok(Self {
            version: 1,
            action,
            nonce,
        })
    }
    pub fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() > super::plugins::MAX_ATTACHMENT_FRAME_BYTES {
            return Err("peer_management_protocol");
        }
        let JsonObject(value): JsonObject<Self> =
            serde_json::from_slice(bytes).map_err(|_| "peer_management_protocol")?;
        if value.nonce == [0; 32] || bytes.len() > value.size_limit() {
            return Err("peer_management_protocol");
        }
        validate_action(&value.action)?;
        Ok(value)
    }
    pub fn size_limit(&self) -> usize {
        if matches!(
            self.action,
            Action::Participant(Participant::Call {
                attachment: true,
                ..
            })
        ) {
            super::plugins::MAX_ATTACHMENT_FRAME_BYTES
        } else {
            MAX_BYTES
        }
    }
    pub fn bytes(&self) -> Result<Zeroizing<Vec<u8>>, &'static str> {
        super::json_frame(&[], self, self.size_limit()).map_err(|_| "peer_management_protocol")
    }
    pub fn confirmation(&self, selected: &UserSelection) -> Result<[u8; 32], &'static str> {
        confirmation_digest(selected, &self.bytes()?)
    }
}

fn confirmation_digest(selected: &UserSelection, request: &[u8]) -> Result<[u8; 32], &'static str> {
    let mut digest = Context::new(&SHA256);
    digest.update(b"Ekdys administrator management\0\x01");
    digest.update(&selected.to_bytes()?);
    digest.update(request);
    Ok(digest.finish().as_ref().try_into().expect("SHA256 size"))
}

pub fn response(
    confirmation: &[u8; 32],
    result: &serde_json::Value,
    limit: usize,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    super::json_frame(confirmation, result, limit).map_err(|_| "account_management_result_invalid")
}
pub fn identity(selected: &UserSelection) -> Result<Vec<u8>, &'static str> {
    password::identity_for(selected, 2)
}

/// Confirmation dispatch is the uncertainty boundary; the caller also applies
/// this classification to TLS shutdown and local receipt-delivery failures.
#[derive(Default)]
pub struct Confirmation(std::cell::Cell<bool>);
impl Confirmation {
    pub fn result<T>(&self, result: Result<T, &'static str>) -> Result<T, &'static str> {
        result.map_err(|code| {
            if self.0.get() {
                if code.contains("cleanup_failed") {
                    "peer_management_unknown_cleanup_failed"
                } else {
                    "peer_management_unknown"
                }
            } else {
                code
            }
        })
    }
}
pub fn execute(
    conversation: &mut Conversation<'_, '_>,
    selected: &UserSelection,
    password: Zeroizing<String>,
    request: &Request,
    confirm: impl FnOnce(&[u8; 32]) -> Result<[u8; 32], &'static str>,
    confirmation: &Confirmation,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    execute_public(
        conversation,
        &password::LoginName::Subject(selected.clone()),
        password::Credential::Password(password),
        request,
        confirm,
        confirmation,
    )
}

pub fn execute_public(
    conversation: &mut Conversation<'_, '_>,
    login: &password::LoginName<'_>,
    credential: password::Credential,
    request: &Request,
    confirm: impl FnOnce(&[u8; 32]) -> Result<[u8; 32], &'static str>,
    confirmation: &Confirmation,
) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    let selected = match login {
        password::LoginName::Subject(selected) => {
            password::authenticate_public(
                conversation,
                selected,
                &credential,
                &identity(selected)?,
            )?;
            selected.clone()
        }
        password::LoginName::Mailbox(login) if request.action == Action::Status => {
            login.authenticate(conversation, &credential, 2)?
        }
        _ => return Err("peer_management_protocol"),
    };
    let bytes = request.bytes()?;
    conversation.send_bounded(&bytes, request.size_limit())?;
    let expected = confirmation_digest(&selected, &bytes)?;
    drop(bytes);
    if request.action.changes_state() {
        if conversation.receive()?.as_slice() != expected {
            return Err("peer_management_protocol");
        }
        if confirm(&expected)? != expected {
            return Err("peer_management_confirmation");
        }
        conversation.check_release()?;
        let mut frame = Zeroizing::new(expected.to_vec());
        if let Some(password) = credential.password() {
            frame.extend_from_slice(password.as_bytes());
        }
        confirmation.0.set(true);
        conversation.send(&frame)?;
    }
    drop(credential);
    let response = conversation.receive_bounded(request.size_limit())?;
    if response.len() < 33 || response[..32] != expected {
        return Err("peer_management_protocol");
    }
    let raw = std::str::from_utf8(&response[32..]).map_err(|_| "peer_management_protocol")?;
    let value = ekdys_core::parse_json(raw).map_err(|_| "peer_management_protocol")?;
    if !value.is_object() {
        return Err("peer_management_protocol");
    }
    conversation.check_release()?;
    if matches!(login, password::LoginName::Mailbox(_)) {
        let mut status = value;
        status["accountId"] = ekdys_core::encoding::encode_user_id(&selected.user).into();
        return serde_json::to_vec(&status)
            .map(Zeroizing::new)
            .map_err(|_| "peer_management_protocol");
    }
    Ok(Zeroizing::new(response[32..].to_vec()))
}

#[cfg(test)]
mod response_tests {
    use super::*;

    #[test]
    fn policy_writes_require_the_exact_scope_from_a_directory_read() {
        use serde_json::json;
        for (policy, mut update, invalid) in [
            (
                "file-transfer-policy",
                json!({
                    "operation":"set", "revision":0, "enabled":true, "maxBytes":"4096"
                }),
                "file_transfer_limit_invalid",
            ),
            (
                "profile-moderation",
                json!({
                    "operation":"configure", "revision":0, "avatar_review":true, "nickname_filter":false, "words":[]
                }),
                "profile_moderation_invalid",
            ),
        ] {
            let action = |value: &serde_json::Value| {
                serde_json::from_value::<Action>(json!({(policy):value}))
            };
            assert!(action(&update).is_err());
            for bad in ["a".repeat(63), "x".repeat(64), "a".repeat(65)] {
                update["scope"] = bad.into();
                assert_eq!(Request::new(action(&update).unwrap()).err(), Some(invalid));
            }
            update["scope"] = "a".repeat(64).into();
            let change = action(&update).unwrap();
            let request = Request::new(change.clone()).unwrap();
            assert_eq!(
                Request::parse(&request.bytes().unwrap()).unwrap().action,
                change
            );
        }
    }

    #[test]
    fn participant_pages_use_the_attachment_budget_in_both_directions() {
        let call = |attachment, value| {
            Request::new(Action::Participant(Participant::Call {
                package: "ab".repeat(32),
                generation: 1,
                attachment,
                value,
            }))
        };
        let page = "a".repeat(12 * 1024);
        let upload = call(true, page.clone()).unwrap();
        assert!(Request::parse(&upload.bytes().unwrap()).is_ok());
        assert!(call(false, page.clone()).is_err());
        let reply = serde_json::json!({"state":"read","value":page});
        for attachment in [false, true] {
            let read = call(attachment, "read".into()).unwrap();
            let received = Request::parse(&read.bytes().unwrap()).unwrap();
            assert_eq!(
                response(&[7; 32], &reply, received.size_limit()).is_ok(),
                attachment
            );
        }
    }

    #[test]
    fn response_budget_includes_confirmation_and_json_escaping() {
        let prefix = [7; 32];
        let text = "\n".repeat((MAX_BYTES - prefix.len() - 2) / 2);
        let value = serde_json::Value::String(text.clone());
        let frame = response(&prefix, &value, MAX_BYTES).unwrap();
        assert_eq!(frame.len(), MAX_BYTES);
        assert_eq!(frame[..prefix.len()], prefix);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&frame[prefix.len()..]).unwrap(),
            value
        );
        assert_eq!(
            response(&prefix, &serde_json::Value::String(text + "x"), MAX_BYTES).unwrap_err(),
            "account_management_result_invalid"
        );
    }
}
