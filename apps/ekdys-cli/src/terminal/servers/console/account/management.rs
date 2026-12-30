//! Private human frontend for the same structured management client.
use super::*;
use ekdys_cli::servers::{AdministratorLogin, ServerAccess};
use ekdys_peer::account::management::{Action, MAX_BYTES, NativeUpdateSelection};
pub(super) fn run(terminal: &Console, registry: &Registry) -> Result<(), &'static str> {
    let server = terminal.line("Local server ID: ", 64)?;
    let instance = terminal.line(
        "Independently selected administrator instance (64 hex): ",
        64,
    )?;
    let deployment = terminal.line("Independently selected deployment (64 hex): ", 64)?;
    let user = terminal.line("Administrator ID (user: plus 32 hex): ", 37)?;
    let selected = UserSelection::new(&instance, &deployment, &user)?;
    let action=terminal.line("Management action (status/logs/start/stop/restart, check-native-update/apply-native-update, select-plan, publish-packages/configuration, start/stop-application/extension, approve/revoke-application/storage-read/storage-write/extension-subscribe/extension-read/extension-invoke, lock/unlock-authorization, open-storage, plugin, announcement, users, user-details, network-policy, file-transfer-policy, runtime-policy, profile-moderation, registration): ",32)?;
    let action = match action.as_str() {
        "check-native-update" => Action::CheckNativeUpdate,
        "apply-native-update" => Action::ApplyNativeUpdate(NativeUpdateSelection {
            current: terminal
                .line("Current release record SHA-256: ", 64)?
                .as_str()
                .to_owned(),
            candidate: terminal
                .line("Candidate release record SHA-256: ", 64)?
                .as_str()
                .to_owned(),
        }),
        "select-plan" | "publish-packages" | "publish-configuration" => {
            let hash = terminal.line(
                "Independently selected management or publication plan hash (64 hex): ",
                64,
            )?;
            let hash = parse_hex(&hash).ok_or("server_request_invalid")?;
            match action.as_str() {
                "select-plan" => Action::SelectPlan(hash),
                "publish-packages" => Action::PublishPackages(hash),
                _ => Action::PublishConfiguration(hash),
            }
        }
        "plugin" => {
            let plugin = terminal.line("Plugin ID: ", 64)?;
            let value = terminal.line("Plugin management request JSON: ", 176)?;
            Action::Plugin(ekdys_peer::account::management::PluginCommand {
                plugin: plugin.as_str().to_owned(),
                value: value.as_str().to_owned(),
            })
        }
        "announcement" => {
            use ekdys_peer::account::announcement::{
                Change, MAX_RECIPIENTS, MAX_TEXT_BYTES, MAX_TITLE_BYTES, Style, Trigger,
            };
            let operation = terminal.line("Announcement action (list/create/remove): ", 6)?;
            let change = match operation.as_str() {
                "list" => Change::List,
                "remove" => Change::Remove {
                    id: terminal.line("Rule ID: ", 32)?.as_str().to_owned(),
                },
                "create" => {
                    let title = terminal
                        .line("Announcement title: ", MAX_TITLE_BYTES)?
                        .trim()
                        .to_owned();
                    let style = match terminal.line("Style (dialog/toast): ", 6)?.as_str() {
                        "dialog" => Style::Dialog,
                        "toast" => Style::Toast,
                        _ => return Err("server_request_invalid"),
                    };
                    let trigger = match terminal
                        .line("Trigger (immediate/scheduled/daily/first_connection): ", 16)?
                        .as_str()
                    {
                        "immediate" => Trigger::Immediate,
                        "scheduled" => Trigger::Scheduled,
                        "daily" => Trigger::Daily,
                        "first_connection" => Trigger::FirstConnection,
                        _ => return Err("server_request_invalid"),
                    };
                    let at = match trigger {
                        Trigger::Scheduled | Trigger::Daily => Some(
                            terminal
                                .line("Start (Unix milliseconds UTC): ", 13)?
                                .parse()
                                .map_err(|_| "announcement_schedule_invalid")?,
                        ),
                        _ => None,
                    };
                    let text = terminal
                        .line("Announcement text: ", MAX_TEXT_BYTES)?
                        .trim()
                        .to_owned();
                    let recipients = terminal.line(
                        "Recipient account IDs, separated by spaces (empty for all users): ",
                        MAX_RECIPIENTS * 38,
                    )?;
                    let recipients: Vec<_> = recipients
                        .split_ascii_whitespace()
                        .map(str::to_owned)
                        .collect();
                    Change::Create {
                        style,
                        title,
                        trigger,
                        at,
                        recipients: (!recipients.is_empty()).then_some(recipients),
                        text,
                    }
                }
                _ => return Err("server_request_invalid"),
            };
            change.validate()?;
            Action::Announcement(change)
        }
        "network-policy" => {
            let input = terminal.line(
                "Network policy JSON (read/set with scope and revision): ",
                MAX_BYTES,
            )?;
            let ekdys_core::JsonObject(change) =
                serde_json::from_str(&input).map_err(|_| "network_policy_invalid")?;
            Action::NetworkPolicy(change)
        }
        "file-transfer-policy" => {
            let input = terminal.line(
                "File transfer policy JSON (read/set with scope and revision): ",
                MAX_BYTES,
            )?;
            let ekdys_core::JsonObject(action) =
                serde_json::from_str(&input).map_err(|_| "file_transfer_limit_invalid")?;
            Action::FileTransferPolicy(action)
        }
        "runtime-policy" => {
            let input = terminal.line(
                "Runtime policy JSON (read/set with scope and revision, omit automatic limits): ",
                MAX_BYTES,
            )?;
            let ekdys_core::JsonObject(action) =
                serde_json::from_str(&input).map_err(|_| "runtime_policy_invalid")?;
            Action::RuntimePolicy(action)
        }
        "profile-moderation" => {
            let input = terminal.line(
                "Profile moderation request JSON (policy/configure with scope and revision/pending/queue/preview/decide): ",
                MAX_BYTES,
            )?;
            let ekdys_core::JsonObject(action) =
                serde_json::from_str(&input).map_err(|_| "profile_moderation_invalid")?;
            Action::ProfileModeration(action)
        }
        "logs" => {
            let page = terminal.line("Before page (empty for latest): ", 20)?;
            let before = if page.is_empty() {
                None
            } else {
                Some(page.parse().map_err(|_| "server_request_invalid")?)
            };
            Action::Logs(ekdys_peer::account::management::LogPage {
                before,
                ..Default::default()
            })
        }
        "user-details" => Action::UserDetails {
            user: terminal.line("User ID: ", 37)?.to_string(),
        },
        "users" => {
            let query = terminal.line("User ID or exact email (empty for all): ", 254)?;
            let after = terminal.line("Next page cursor (empty for first page): ", 37)?;
            Action::Users(ekdys_peer::account::management::UserPage {
                after: (!after.is_empty()).then(|| after.as_str().to_owned()),
                query: (!query.is_empty()).then(|| query.as_str().to_owned()),
            })
        }
        "registration" => {
            use ekdys_peer::account::registration::Change;
            let operation =
                terminal.line("Registration (list/approve/reject/require/open/get-mail-domains/set-mail-domains/get-mail-template/set-mail-template): ", 17)?;
            let change = match operation.as_str() {
                "list" => {
                    let after = terminal.line("Next page cursor (empty for first page): ", 32)?;
                    Change::List {
                        after: (!after.is_empty()).then(|| after.as_str().to_owned()),
                    }
                }
                "approve" | "reject" => Change::Decide {
                    id: terminal
                        .line("Registration request ID: ", 32)?
                        .as_str()
                        .to_owned(),
                    approved: operation.as_str() == "approve",
                },
                "require" | "open" => Change::Require {
                    required: operation.as_str() == "require",
                },
                "get-mail-domains" => Change::GetMailDomains,
                "set-mail-domains" => {
                    let text = terminal.line(
                        "Allowed email domains separated by spaces (empty allows all): ",
                        2304,
                    )?;
                    Change::SetMailDomains {
                        domains: text.split_ascii_whitespace().map(str::to_owned).collect(),
                    }
                }
                "get-mail-template" => Change::GetMailTemplate,
                "set-mail-template" => {
                    let request = terminal.line(
                        "Template request JSON (operation, revision, template or null; escape Unicode and newlines): ",
                        4096,
                    )?;
                    let ekdys_core::JsonObject(change) =
                        serde_json::from_str::<ekdys_core::JsonObject<Change>>(&request)
                            .map_err(|_| "registration_mail_template_invalid")?;
                    if !matches!(change, Change::SetMailTemplate { .. }) {
                        return Err("registration_mail_template_invalid");
                    }
                    change
                }
                _ => return Err("server_request_invalid"),
            };
            change.validate()?;
            Action::Registration(change)
        }
        value => serde_json::from_value(serde_json::Value::String(value.to_owned()))
            .map_err(|_| "server_request_invalid")?,
    };
    let password = terminal.line("Administrator password (64 hex): ", 64)?;
    let chain_path = terminal.line("Public admitted client certificate chain PEM file: ", 4096)?;
    let chain = Zeroizing::new(
        files::read(Path::new(chain_path.as_str()), 32768, false)
            .map_err(|_| "server_client_chain_invalid")?,
    );
    let encoded = terminal.line(
        "TLS private key PEM bytes (hex, from independent custody): ",
        65536,
    )?;
    let key = decode(&encoded)?;
    drop(encoded);
    let expires = deadline(terminal);
    let cancelled = || terminal.check().is_err();
    let display = action.clone();
    registry.manage_server(AdministratorLogin{access:ServerAccess{server:&server,chain:&chain,key},selected:&selected,password},action,&Control::new(expires,&cancelled),|hash|{
        show(terminal,&serde_json::json!({"deployment":deployment.as_str(),"instance":instance.as_str(),"action":display,"confirmation":encode_hex(hash)}),expires)?;
        let confirmed=terminal.line_until("Confirm exactly this action and instance by entering the displayed digest: ",64,expires)?;
        parse_hex(&confirmed).ok_or("server_request_invalid")
    },|receipt,current|{
        current()?;
        terminal.show_until(&receipt,expires)?;
        terminal.show_until(b"\n",expires)?;
        current()
    })
}
