//! Executes one authorized plugin request through its account's exact lease.
use super::{Account, CallError, Capability, Decisions, Lease, OpenReply, PluginLease, Runtime};
use ekdys_core::parse_json;
use ekdys_peer::Traffic;
use ekdys_peer::account::{
    avatar,
    plugins::{CallReply, DELETED_ACCOUNT_IDS, MAX_ACCOUNT_PROJECTION_REFS, validate_call},
};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::json;
use zeroize::Zeroizing;

enum Connection {
    Opened(PluginLease),
    Denied(&'static str),
}

// Called only for a new connection. Only an explicit refusal is safe to
// follow with a foreground opening. A business operation is sent at most once.
fn open_lease(
    mut background: bool,
    mut open: impl FnMut(bool) -> Result<OpenReply<Lease>, &'static str>,
    check: impl Fn() -> Result<(), CallError>,
) -> Result<Connection, CallError> {
    let mut reply = open(background).map_err(|_| "account_workspace_transport")?;
    if background && matches!(reply, OpenReply::Denied) {
        check()?;
        background = false;
        reply = open(false).map_err(|_| "account_workspace_transport")?;
    }
    Ok(match reply {
        OpenReply::Opened(id) => Connection::Opened(PluginLease { id, background }),
        OpenReply::PackageNotSelected => Connection::Denied("package_not_selected"),
        OpenReply::ServiceUnavailable => Connection::Denied("service_unavailable"),
        OpenReply::Denied => Connection::Denied("denied"),
    })
}

pub(super) fn evaluate(
    runtime: &Runtime<'_>,
    input: &str,
    account: &mut Account<'_>,
    lease: &mut Option<PluginLease>,
    decisions: Option<&(&dyn Decisions, String)>,
) -> Result<String, CallError> {
    let plugin = &runtime.package.manifest().name;
    let Ok(ticket) = runtime.host.begin_call(plugin, Capability::AccountInvoke) else {
        return runtime.evaluate(input);
    };
    let background = runtime
        .host
        .begin_call(plugin, Capability::BackgroundRun)
        .ok();
    let check = || -> Result<(), CallError> {
        (account.current)()?;
        runtime.check_account(decisions)?;
        runtime
            .host
            .validate_call(plugin, &ticket, Capability::AccountInvoke)
            .map_err(|error| error.code())?;
        if let Some(permit) = &background {
            runtime
                .host
                .validate_call(plugin, permit, Capability::BackgroundRun)
                .map_err(|_| "gui_background_denied")?;
        }
        Ok(())
    };
    check()?;
    let mut body = parse_json(input).map_err(|_| "account_workspace_input")?;
    let mut request_id = [0; 16];
    SystemRandom::new()
        .fill(&mut request_id)
        .map_err(|_| "account_workspace_random")?;
    body["account"] =
        json!({"id":account.user, "requestId":ekdys_core::encoding::encode_hex(&request_id)});
    if account.attachment {
        body["account"]["matchStagingReceipt"] = true.into();
        body["account"]["readAttachmentPart"] = true.into();
    }
    let output = runtime.evaluate(&Zeroizing::new(body.to_string()))?;
    let result = parse_json(&output).map_err(|_| "account_workspace_output")?;
    let Some(intent) = result.get("accountRequest") else {
        check()?;
        return Ok(output);
    };
    let expected = result
        .get("stagingReceipt")
        .map(|receipt| {
            receipt
                .as_str()
                .filter(|text| account.attachment && (1..=256).contains(&text.len()))
                .ok_or("account_workspace_request")
        })
        .transpose()?;
    let read_part = result
        .get("readPart")
        .map(|part| {
            part.as_u64()
                .filter(|_| account.attachment && expected.is_none())
                .ok_or("account_workspace_request")
        })
        .transpose()?;
    let value = intent
        .as_str()
        .filter(|value| {
            result.as_object().is_some_and(|fields| {
                fields.len() == 1 + usize::from(expected.is_some() || read_part.is_some())
            }) && validate_call(value, account.attachment).is_ok()
                && !value.starts_with(ekdys_core::PLUGIN_API_REQUEST_PREFIX)
        })
        .ok_or("account_workspace_request")?;
    check()?;
    let digest = runtime.package.sha256();
    if lease.is_none() {
        match open_lease(
            background.is_some(),
            |background| account.session.open_plugin(digest, background),
            check,
        )? {
            Connection::Opened(opened) => *lease = Some(opened),
            Connection::Denied(reason) => account.plugin_denied = Some(reason),
        }
    }
    check()?;
    let mut reply = if let Some(lease) = lease.as_ref() {
        if let Some(traffic) = account.traffic {
            traffic.restart();
        }
        let reply = account
            .session
            .call_plugin(digest, &lease.id, value, account.attachment)
            .map_err(|code| {
                if code == "account_plugin_call_unknown" {
                    code
                } else {
                    "account_workspace_transport"
                }
            })?;
        account.sample = account.traffic.map(Traffic::take_sample);
        reply
    } else {
        CallReply::Denied
    };
    account.committed = matches!(reply, CallReply::Committed(_) | CallReply::Unknown);
    check()?;
    // Only the authenticated response can acknowledge this particular fragment.
    // All other results still go through the plugin, including size-policy changes.
    if let CallReply::Read(actual) | CallReply::Committed(actual) = &reply
        && expected == Some(actual.as_str())
    {
        return Ok(r#"{"attachmentStaged":true}"#.into());
    }
    // The widget owner still checks the action, expected decoded length,
    // canonical encoding and current grant before releasing this read.
    if let (Some(part), CallReply::Read(actual)) = (read_part, &reply)
        && let Ok(value) = parse_json(actual)
        && value.as_object().is_some_and(|fields| fields.len() == 2)
        && value["part"].as_u64() == Some(part)
        && let Some(data) = value["data"].as_str()
    {
        return Ok(json!({"attachmentPart": data}).to_string());
    }
    if let CallReply::Read(value) | CallReply::Committed(value) = &mut reply
        && (value.contains(avatar::PREVIEWS_FIELD) || value.contains(DELETED_ACCOUNT_IDS))
        && let Ok(mut object) = parse_json(value)
        && let Some(fields) = object.as_object_mut()
    {
        if let Some(ids) = fields.get(DELETED_ACCOUNT_IDS)
            && ids.as_array().is_some_and(|ids| {
                !ids.is_empty()
                    && ids.len() <= MAX_ACCOUNT_PROJECTION_REFS
                    && ids.iter().all(|id| {
                        id.as_str()
                            .and_then(ekdys_core::encoding::parse_user_id)
                            .is_some()
                    })
            })
        {
            account.deleted_account_ids = Some(ids.clone());
        }
        if let Some(previews) = fields.remove(avatar::PREVIEWS_FIELD) {
            if let Some(fields) = previews.as_object()
                && !fields.is_empty()
                && fields.len() <= avatar::MAX_PREVIEWS
                && fields.iter().all(|(id, preview)| {
                    ekdys_core::encoding::parse_user_id(id).is_some()
                        && preview.as_str().is_some_and(|encoded| {
                            encoded.len() == data_encoding::BASE64.encode_len(avatar::PREVIEW_BYTES)
                                && data_encoding::BASE64
                                    .decode(encoded.as_bytes())
                                    .is_ok_and(|bytes| bytes.len() == avatar::PREVIEW_BYTES)
                        })
                })
            {
                account.avatar_previews = Some(previews);
            }
            *value = Zeroizing::new(object.to_string());
        }
    }
    body["accountResult"] = match &reply {
        CallReply::Read(value) => json!({"status":"read","value":value.as_str()}),
        CallReply::Committed(value) => json!({"status":"committed","value":value.as_str()}),
        CallReply::Denied => json!({"status":"denied"}),
        CallReply::Rejected => json!({"status":"rejected"}),
        CallReply::Unknown => return Err("account_workspace_unknown".into()),
    };
    if matches!(reply, CallReply::Denied) && account.plugin_denied.is_none() {
        account.plugin_denied = Some("denied");
    }
    if let CallReply::Denied = reply
        && let Some(lease) = lease.take()
    {
        account
            .session
            .close_plugin(digest, &lease.id)
            .map_err(|_| "account_workspace_transport")?;
    }
    let output = runtime.evaluate(&Zeroizing::new(body.to_string()))?;
    check()?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_refused_new_background_lease_can_try_foreground() {
        for (allow, grant, expected) in [
            (true, true, vec![true]),
            (true, false, vec![true, false]),
            (false, true, vec![false]),
        ] {
            let mut attempts = vec![];
            let Connection::Opened(opened) = open_lease(
                allow,
                |background| {
                    attempts.push(background);
                    Ok(if background && !grant {
                        OpenReply::Denied
                    } else {
                        OpenReply::Opened(Zeroizing::new([5; 32]))
                    })
                },
                || Ok(()),
            )
            .unwrap() else {
                panic!("expected an open lease")
            };
            assert_eq!(attempts, expected);
            assert_eq!(opened.background, allow && grant);
        }
        for reply in [
            Ok(OpenReply::ServiceUnavailable),
            Ok(OpenReply::PackageNotSelected),
            Err("timeout"),
        ] {
            let mut once = Some(reply);
            let result = open_lease(
                true,
                |background| {
                    assert!(background);
                    once.take().unwrap()
                },
                || panic!("must not retry"),
            );
            assert!(matches!(result, Err(_) | Ok(Connection::Denied(_))));
        }
        let revoked = open_lease(
            true,
            |background| {
                assert!(background);
                Ok(OpenReply::Denied)
            },
            || Err("gui_permission_state_changed".into()),
        );
        assert_eq!(
            revoked.err().unwrap().code(),
            "gui_permission_state_changed"
        );
    }
}
