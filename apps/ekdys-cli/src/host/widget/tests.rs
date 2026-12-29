use super::*;
use ekdys_core::{Consent, Manifest};
use serde_json::json;
use std::time::Duration;

const MANIFEST: &str = include_str!("../../../../../tests/fixtures/plugins/probe-js/plugin.json");

fn enabled() -> (Host, String) {
    let manifest = Manifest::parse(MANIFEST).unwrap();
    let id = manifest.name.clone();
    let mut host = Host::new().unwrap();
    host.install(manifest).unwrap();
    host.decide(
        &id,
        Capability::Echo,
        Consent::Allow,
        Duration::from_secs(300),
    )
    .unwrap();
    host.enable(&id).unwrap();
    (host, id)
}

fn snapshot(count: u32) -> String {
    json!({"widgetVersion":1,"state":{"count":count},"view":{"text":format!("Count: {count}"),"actions":[{"id":"increment","label":"Increment"}]}}).to_string()
}

#[test]
fn shortcut_menu_references_only_distinct_actions_in_the_current_view() {
    let (host, plugin) = enabled();
    let mount = |ids: Value| {
        let reply = json!({"widgetVersion":1,"state":null,"view":{
            "text":"", "actions":[{"id":"refresh","label":"Refresh"}],
            "shortcutActions":ids,
        }});
        WidgetSession::mount(&host, &plugin, |_| Ok(reply.to_string()))
    };
    assert!(mount(json!(["refresh"])).is_ok());
    for invalid in [
        Value::Null,
        json!([]),
        json!({"0":"refresh"}),
        json!([1]),
        json!(["unknown"]),
        json!(["refresh", "refresh"]),
    ] {
        assert!(mount(invalid).is_err());
    }
}

#[test]
fn standalone_page_references_only_current_actions() {
    let (host, plugin) = enabled();
    let mount = |page: Value, extra: Value| {
        let mut view = json!({"page":page,"text":"", "actions":[{"id":"back","label":"Back"}]});
        view.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let reply = json!({"widgetVersion":1,"state":null,"view":view});
        WidgetSession::mount(&host, &plugin, |_| Ok(reply.to_string()))
    };
    let page = json!({"type":"form","title":"Setup","backAction":"back"});
    assert!(mount(page.clone(), json!({})).is_ok());
    assert!(mount(page.clone(), json!({"settings":[]})).is_err());
    for (field, value) in [
        ("headerAction", json!("back")),
        ("backAction", json!("missing")),
        ("notice", Value::Null),
        ("type", json!({"form":null})),
        ("title", json!("")),
    ] {
        let mut invalid = page.clone();
        invalid[field] = value;
        assert!(mount(invalid, json!({})).is_err());
    }
}

#[test]
fn navigation_indicator_round_trips_only_declared_icons_and_display_text() {
    let (host, plugin) = enabled();
    let mount = |indicator: Value| {
        let view = json!({"widgetVersion":1,"state":null,"view":{
            "text":"", "actions":[], "layout":"conversation",
            "navigation":{"id":"choose","label":"Pages","emptyText":"Empty",
                "selected":"one","items":[{"id":"one","label":"Page","indicator":indicator}]}
        }});
        WidgetSession::mount(&host, &plugin, |_| Ok(view.to_string()))
    };
    assert!(mount(json!({"icon":"bellOff","label":"Quiet"})).is_ok());
    for invalid in [
        Value::Null,
        json!({"icon":"custom","label":"Quiet"}),
        json!({"icon":{"bellOff":null},"label":"Quiet"}),
        json!({"icon":"bellOff","label":""}),
        json!({"icon":"bellOff","label":"Quiet","extra":0}),
    ] {
        assert!(mount(invalid).is_err());
    }
}

#[test]
fn quoted_input_carries_only_a_current_message_id_and_bounded_range() {
    let (host, plugin) = enabled();
    let view = json!({"widgetVersion":1,"state":null,"view":{
        "text":"", "actions":[], "layout":"conversation",
        "input":{"id":"send","label":"Message","maxBytes":384},
        "attachments":{"send":"send-file","read":"read-file","label":"File","maxBytes":4608,"maxCount":1,"formats":["txt"]},
        "navigation":{"id":"choose","label":"Messages","emptyText":"Empty",
            "selected":"room","items":[{"id":"room","label":"Room"}]},
        "items":[{"id":"first","side":"incoming","text":"😀 文字","canQuote":true,"menuAction":{"id":"read","label":"Read through"}},
            {"id":"second","side":"incoming","text":"Unavailable"},
            {"id":"file","side":"incoming","text":"notes.txt","attachmentBytes":16,
                "attachmentSha256":"a".repeat(64),"attachmentName":"notes.txt","canQuote":true}]
    }})
    .to_string();
    let mut session = WidgetSession::mount(&host, &plugin, |_| Ok(view.clone())).unwrap();
    assert!(session.submit(&host, 1, "read", "first".into()).is_ok());
    assert!(session.submit(&host, 1, "read", "second".into()).is_err());
    assert!(session.action(&host, 1, "read").is_err());
    let quote = |id: &str, start: usize, end: usize| QuoteSelection {
        id: id.into(),
        range: Some(TextRange { start, end }),
    };
    for choice in [
        quote("first", 1, 2),
        quote("first", 2, 5),
        quote("second", 0, 1),
        quote("file", 0, 1),
    ] {
        assert_eq!(
            session
                .submit_with_quote(&host, 1, "send", "reply".into(), Some(choice))
                .unwrap_err(),
            "widget_quote_invalid"
        );
    }
    assert!(
        session
            .submit_with_quote(
                &host,
                1,
                "send",
                "reply".into(),
                Some(QuoteSelection {
                    id: "file".into(),
                    range: None,
                })
            )
            .is_ok()
    );
    assert_eq!(
        session
            .submit_with_quote(
                &host,
                1,
                "choose",
                "room".into(),
                Some(quote("first", 0, 1))
            )
            .unwrap_err(),
        "widget_quote_invalid"
    );
    let action = session
        .submit_with_quote(&host, 1, "send", "reply".into(), Some(quote("first", 2, 4)))
        .unwrap();
    session
        .dispatch(&host, action, |input| {
            assert_eq!(
                parse_json(input).unwrap()["event"],
                json!({"action":"send","value":"reply",
            "quote":{"id":"first","range":{"start":2,"end":4}}})
            );
            let mut updated = parse_json(&view).unwrap();
            updated["view"]["items"][0] = json!({
                "id":"first", "side":"incoming", "text":null
            });
            Ok(updated.to_string())
        })
        .unwrap();
    assert_eq!(
        session
            .submit_with_quote(&host, 1, "send", "reply".into(), Some(quote("first", 0, 1)))
            .unwrap_err(),
        STALE
    );
    let updated = serde_json::to_value(session.snapshot(&host).unwrap()).unwrap();
    assert_eq!(
        updated["view"]["items"][0],
        json!({"id":"first", "side":"incoming", "text":null})
    );
    assert_eq!(
        session
            .submit_with_quote(&host, 2, "send", "reply".into(), Some(quote("first", 0, 1)))
            .unwrap_err(),
        "widget_quote_invalid"
    );
    assert!(session.submit(&host, 2, "send", "reply".into()).is_ok());
    assert!(session.submit(&host, 2, "read", "first".into()).is_err());
}

fn mounted(host: &Host, id: &str) -> WidgetSession {
    WidgetSession::mount(host, id, |input| {
        assert_eq!(
            parse_json(input).unwrap(),
            json!({"widgetVersion":1,"state":null,"event":null,"granted":[]})
        );
        Ok(snapshot(0))
    })
    .unwrap()
}

#[test]
fn conversation_toolbar_uses_the_current_declared_action() {
    let fixtures: serde_json::Value =
        serde_json::from_str(include_str!("../../../../../tests/fixtures/widgets.json")).unwrap();
    for fixture in fixtures.as_array().unwrap().iter().filter(|fixture| {
        let name = fixture["name"].as_str().unwrap();
        name.contains("toolbar") || name.contains("header") || name.starts_with("dialog ")
    }) {
        let text = fixture["text"].as_str().unwrap();
        let result = WidgetSnapshot::parse(text);
        assert_eq!(
            result.is_ok(),
            fixture["valid"].as_bool().unwrap(),
            "{}",
            fixture["name"]
        );
    }
}

#[test]
fn setting_changes_use_the_observed_snapshot_and_current_grant() {
    let (mut host, id) = enabled();
    let snapshot = |enabled| {
        json!({"widgetVersion":1,"state":null,"view":{
            "text":"", "actions":[],
            "settings":[{"id":"compact","label":"Compact layout","enabled":enabled}]
        }})
        .to_string()
    };
    let mut session = WidgetSession::mount(&host, &id, |_| Ok(snapshot(false))).unwrap();
    for invalid in ["True", "1", "false\n", ""] {
        assert_eq!(
            session
                .submit(&host, 1, "compact", invalid.into())
                .unwrap_err(),
            "widget_setting_invalid"
        );
    }
    let action = session.submit(&host, 1, "compact", "true".into()).unwrap();
    session
        .dispatch(&host, action, |input| {
            assert_eq!(
                parse_json(input).unwrap()["event"],
                json!({"action":"compact","value":"true"})
            );
            Ok(snapshot(true))
        })
        .unwrap();
    assert!(session.snapshot(&host).unwrap().view().settings[0].enabled);
    assert_eq!(
        session
            .submit(&host, 1, "compact", "false".into())
            .unwrap_err(),
        STALE
    );
    let action = session.submit(&host, 2, "compact", "false".into()).unwrap();
    host.disable(&id).unwrap();
    assert_eq!(
        session
            .dispatch(&host, action, |_| panic!(
                "stale setting reached the worker"
            ))
            .unwrap_err()
            .code(),
        "stale_ticket"
    );
}

#[test]
fn workspace_navigation_dispatches_only_entries_from_the_observed_revision() {
    let (host, id) = enabled();
    let snapshot = |entries: Value| {
        json!({"widgetVersion":1,"state":null,"view":{
            "text":"", "actions":[], "navigation":{"id":"choose","label":"Pages",
            "emptyText":"Empty","selected":null,"items":entries}
        }})
        .to_string()
    };
    let mut session = WidgetSession::mount(&host, &id, |_| {
        Ok(snapshot(json!([{"id":"page","label":"Page"}])))
    })
    .unwrap();
    assert_eq!(
        session
            .submit(&host, 1, "choose", "unknown".into())
            .unwrap_err(),
        "widget_navigation_unknown"
    );
    let ticket = session.submit(&host, 1, "choose", "page".into()).unwrap();
    session
        .dispatch(&host, ticket, |input| {
            assert_eq!(
                parse_json(input).unwrap()["event"],
                json!({"action":"choose","value":"page"})
            );
            Ok(snapshot(json!([])))
        })
        .unwrap();
    assert_eq!(
        session
            .submit(&host, 1, "choose", "page".into())
            .unwrap_err(),
        STALE
    );
    assert_eq!(
        session
            .submit(&host, 2, "choose", "page".into())
            .unwrap_err(),
        "widget_navigation_unknown"
    );
}

#[test]
fn entry_actions_require_the_current_target_and_cannot_reuse_old_tickets() {
    let (mut host, plugin) = enabled();
    let view = json!({"widgetVersion":1,"state":null,"view":{
        "text":"", "actions":[], "layout":"conversation",
        "navigation":{"id":"choose","label":"Chats","emptyText":"Empty","selected":null,
            "items":[{"id":"friend","label":"Friend"},{"id":"group","label":"Group"}],
            "entryActions":[{"id":"remove","label":"Remove","items":["friend"],"destructive":true}]}
    }})
    .to_string();
    let mut session = WidgetSession::mount(&host, &plugin, |_| Ok(view.clone())).unwrap();
    assert_eq!(
        session.action(&host, 1, "remove").unwrap_err(),
        "widget_action_unknown"
    );
    assert_eq!(
        session
            .submit(&host, 1, "remove", "group".into())
            .unwrap_err(),
        "widget_navigation_unknown"
    );
    let remove = || session.submit(&host, 1, "remove", "friend".into()).unwrap();
    let (ticket, stale) = (remove(), remove());
    session
        .dispatch(&host, ticket, |input| {
            assert_eq!(
                parse_json(input).unwrap()["event"],
                json!({"action":"remove","value":"friend"})
            );
            Ok(view)
        })
        .unwrap();
    assert_eq!(
        session
            .dispatch(&host, stale, |_| panic!("old action evaluated"))
            .unwrap_err()
            .code(),
        STALE
    );
    let ticket = session.submit(&host, 2, "remove", "friend".into()).unwrap();
    host.disable(&plugin).unwrap();
    assert_eq!(
        session
            .dispatch(&host, ticket, |_| panic!("revoked action evaluated"))
            .unwrap_err()
            .code(),
        "stale_ticket"
    );
}

#[test]
fn text_input_reuses_revision_and_authorization_with_utf8_limits() {
    let (mut host, id) = enabled();
    let snapshot = json!({"widgetVersion":1,"state":null,"view":{
        "text":"", "actions":[], "input":{"id":"send","label":"Message","maxBytes":4}
    }})
    .to_string();
    let mut session = WidgetSession::mount(&host, &id, |_| Ok(snapshot.clone())).unwrap();
    assert_eq!(
        session.action(&host, 1, "send").unwrap_err(),
        "widget_action_unknown"
    );
    assert_eq!(
        session.submit(&host, 1, "other", "ok".into()).unwrap_err(),
        "widget_input_unknown"
    );
    for text in [" ", "\u{feff}", "hi\n", "a\u{2028}", "😀a"] {
        assert_eq!(
            session.submit(&host, 1, "send", text.into()).unwrap_err(),
            "widget_input_invalid"
        );
    }
    let ticket = session.submit(&host, 1, "send", "😀".into()).unwrap();
    session
        .dispatch(&host, ticket, |input| {
            assert_eq!(
                parse_json(input).unwrap()["event"],
                json!({"action":"send","value":"😀"})
            );
            Ok(snapshot)
        })
        .unwrap();
    assert_eq!(session.revision(), 2);
    assert_eq!(
        session.submit(&host, 1, "send", "a".into()).unwrap_err(),
        STALE
    );
    let ticket = session.submit(&host, 2, "send", "a".into()).unwrap();
    host.disable(&id).unwrap();
    assert_eq!(
        session
            .dispatch(&host, ticket, |_| panic!("stale input was executed"))
            .unwrap_err()
            .code(),
        "stale_ticket"
    );
}

#[test]
fn mount_requires_authorization_before_evaluation_and_rejects_invalid_output() {
    let manifest = Manifest::parse(MANIFEST).unwrap();
    let id = manifest.name.clone();
    let mut host = Host::new().unwrap();
    host.install(manifest).unwrap();
    assert_eq!(
        WidgetSession::mount(&host, &id, |_| panic!("unapproved work")).unwrap_err(),
        CallError::from("plugin_disabled")
    );
    let (host, id) = enabled();
    assert_eq!(
        WidgetSession::mount(&host, &id, |_| Ok("{}".into())).unwrap_err(),
        CallError::from(INVALID)
    );
    let session = mounted(&host, &id);
    let diagnostic = format!("{session:?}");
    assert!(!diagnostic.contains("Count"));
    assert!(!diagnostic.contains(&id));
}

#[test]
fn state_transitions_consume_view_revisions_and_reject_unknown_actions() {
    let (host, id) = enabled();
    let mut session = mounted(&host, &id);
    assert_eq!(session.action(&host, 0, "increment").unwrap_err(), STALE);
    assert_eq!(
        session.action(&host, 1, "missing").unwrap_err(),
        "widget_action_unknown"
    );
    let first = session.action(&host, 1, "increment").unwrap();
    let stale = session.action(&host, 1, "increment").unwrap();
    session
        .dispatch(&host, first, |input| {
            assert_eq!(
                parse_json(input).unwrap(),
                json!({"widgetVersion":1,"state":{"count":0},"event":{"action":"increment"},"granted":[]})
            );
            Ok(snapshot(1))
        })
        .unwrap();
    assert_eq!(session.revision(), 2);
    assert_eq!(
        session.snapshot(&host).unwrap().state(),
        &json!({"count":1})
    );
    assert_eq!(
        session.dispatch(&host, stale, |_| panic!("stale work must not run")),
        Err(STALE.into())
    );
}

#[test]
fn invalid_output_and_execution_failure_preserve_state_then_recover() {
    let (host, id) = enabled();
    let mut session = mounted(&host, &id);
    for result in [
        Err("script_execution".into()),
        Ok("{}".into()),
        Ok(format!("{} ", "x".repeat(MAX_JSON_BYTES))),
    ] {
        let action = session.action(&host, 1, "increment").unwrap();
        assert!(session.dispatch(&host, action, |_| result).is_err());
        assert_eq!(session.revision(), 1);
        assert_eq!(
            session.snapshot(&host).unwrap().state(),
            &json!({"count":0})
        );
    }
    let action = session.action(&host, 1, "increment").unwrap();
    session
        .dispatch(&host, action, |_| Ok(snapshot(1)))
        .unwrap();
    assert_eq!(session.revision(), 2);
}

#[test]
fn a_player_is_bound_to_an_installed_resource_before_committing_a_revision() {
    let (host, id) = enabled();
    let mut session = mounted(&host, &id);
    let reply = |media: Value| {
        json!({
            "widgetVersion":1, "state":{"count":1}, "view":{"text":"","actions":[],"media":media}
        })
        .to_string()
    };
    for invalid in [
        Value::Null,
        json!({"resource":"clip.mp4","bytes":1}),
        json!({"resource":"clip.mp4","url":"file.mp4"}),
        json!({"resource":"clip.webm"}),
        json!({"resource":"../clip.mp4"}),
    ] {
        assert_eq!(WidgetSnapshot::parse(&reply(invalid)).unwrap_err(), INVALID);
    }
    let missing = reply(json!({"resource":"clip.mp4"}));
    assert_eq!(
        WidgetSession::mount(&host, &id, |_| Ok(missing.clone())).unwrap_err(),
        CallError::from("package_resources_missing")
    );
    let action = session.action(&host, 1, "increment").unwrap();
    assert_eq!(
        session.dispatch(&host, action, |_| Ok(missing)),
        Err("package_resources_missing".into())
    );
    assert_eq!(session.revision(), 1);
    assert_eq!(
        session.snapshot(&host).unwrap().state(),
        &json!({"count":0})
    );
}

#[test]
fn tickets_cannot_cross_sessions_hosts_or_plugins() {
    let (host, id) = enabled();
    let session = mounted(&host, &id);
    let mut other = mounted(&host, &id);
    let action = session.action(&host, 1, "increment").unwrap();
    assert_eq!(
        other.dispatch(&host, action, |_| panic!("wrong session")),
        Err(STALE.into())
    );
    let (other_host, _) = enabled();
    assert_eq!(session.snapshot(&other_host).unwrap_err(), "stale_ticket");
    assert_eq!(
        session.snapshot(&host).unwrap().state(),
        &json!({"count":0})
    );
    assert_eq!(
        session.action(&other_host, 1, "increment").unwrap_err(),
        "stale_ticket"
    );
    let mut plugin_host = host;
    let mut manifest = Manifest::parse(MANIFEST).unwrap();
    manifest.name = "dev.ekdys.other".into();
    plugin_host.install(manifest.clone()).unwrap();
    plugin_host
        .decide(
            &manifest.name,
            Capability::Echo,
            Consent::Allow,
            Duration::from_secs(300),
        )
        .unwrap();
    plugin_host.enable(&manifest.name).unwrap();
    let mut plugin_session = mounted(&plugin_host, &manifest.name);
    let action = session.action(&plugin_host, 1, "increment").unwrap();
    assert_eq!(
        plugin_session.dispatch(&plugin_host, action, |_| panic!("wrong plugin")),
        Err(STALE.into())
    );
}

#[test]
fn lifecycle_changes_invalidate_the_session_and_pending_actions() {
    for change in ["disable", "revoke", "optional", "reinstall"] {
        let (mut host, id) = enabled();
        let mut session = mounted(&host, &id);
        let before = serde_json::to_value(session.snapshot(&host).unwrap()).unwrap();
        let action = session.action(&host, 1, "increment").unwrap();
        match change {
            "disable" => {
                host.disable(&id).unwrap();
                host.enable(&id).unwrap();
            }
            "revoke" => {
                host.decide(&id, Capability::Echo, Consent::Deny, Duration::ZERO)
                    .unwrap();
            }
            "optional" => {
                host.decide(&id, Capability::Status, Consent::Deny, Duration::ZERO)
                    .unwrap();
            }
            _ => {
                host.uninstall(&id).unwrap();
                host.install(Manifest::parse(MANIFEST).unwrap()).unwrap();
                host.decide(
                    &id,
                    Capability::Echo,
                    Consent::Allow,
                    Duration::from_secs(300),
                )
                .unwrap();
                host.enable(&id).unwrap();
            }
        }
        assert_eq!(session.snapshot(&host).unwrap_err(), "stale_ticket");
        assert_eq!(
            session.action(&host, 1, "increment").unwrap_err(),
            "stale_ticket"
        );
        assert_eq!(
            session.dispatch(&host, action, |_| panic!("invalidated work")),
            Err("stale_ticket".into())
        );
        assert_eq!(session.revision(), 1);
        // Private inspection verifies preservation without adding an unchecked
        // production getter or reading through an invalidated public session.
        assert_eq!(serde_json::to_value(&session.snapshot).unwrap(), before);
    }
}

#[test]
fn state_encoding_over_budget_rejects_before_evaluation_and_preserves_state() {
    let (host, id) = enabled();
    // A legal compact JSON state can expand when its numbers are encoded
    // again (-0 becomes -0.0). The dispatch envelope must still be bounded.
    let state = std::iter::repeat_n("-0", 16_000)
        .collect::<Vec<_>>()
        .join(",");
    let raw = format!(
        r#"{{"widgetVersion":1,"state":[{state}],"view":{{"text":"","actions":[{{"id":"increment","label":"Increment"}}]}}}}"#
    );
    assert!(raw.len() <= MAX_JSON_BYTES);
    let mut session = WidgetSession::mount(&host, &id, |_| Ok(raw)).unwrap();
    let before = serde_json::to_string(session.snapshot(&host).unwrap()).unwrap();
    let action = session.action(&host, 1, "increment").unwrap();
    assert_eq!(
        session.dispatch(&host, action, |_| panic!("oversized input reached worker")),
        Err("widget_input_too_large".into())
    );
    assert_eq!(session.revision(), 1);
    assert_eq!(
        serde_json::to_string(session.snapshot(&host).unwrap()).unwrap(),
        before
    );
}

#[test]
fn revision_exhaustion_is_checked_before_evaluation_and_does_not_change_state() {
    let (host, id) = enabled();
    let mut session = mounted(&host, &id);
    session.revision = MAX_REVISION;
    let action = session.action(&host, MAX_REVISION, "increment").unwrap();
    assert_eq!(
        session.dispatch(&host, action, |_| panic!("exhausted")),
        Err("widget_revision_exhausted".into())
    );
    assert_eq!(session.revision(), MAX_REVISION);
    assert_eq!(
        session.snapshot(&host).unwrap().state(),
        &json!({"count":0})
    );
}

#[test]
fn pending_actions_retain_only_a_small_identity_marker_after_session_drop() {
    let (host, id) = enabled();
    let session = mounted(&host, &id);
    let marker = Arc::downgrade(&session.identity);
    let action = session.action(&host, 1, "increment").unwrap();
    assert_eq!(marker.strong_count(), 2);
    drop(session);
    drop(host);
    assert_eq!(marker.strong_count(), 1);
    assert!(!format!("{action:?}").contains("increment"));
    drop(action);
    assert!(marker.upgrade().is_none());
}

#[test]
fn snapshot_rejects_ambiguous_fields_versions_controls_and_conflicts() {
    let valid = snapshot(0);
    for text in [
        valid.replace("\"widgetVersion\":1", "\"widgetVersion\":2"),
        valid.replace("\"widgetVersion\":1", "\"widgetVersion\":\"1\""),
        valid.replace(
            "\"widgetVersion\":1",
            "\"widgetVersion\":1,\"widgetVersion\":1",
        ),
        valid.replace("\"state\":", "\"approved\":true,\"state\":"),
        valid.replace("\"text\":", "\"html\":\"private\",\"text\":"),
        valid.replace("\"label\":", "\"url\":\"private\",\"label\":"),
        valid.replace("Increment", " \\ufeff "),
        valid.replace("Increment", "private\\u0085value"),
        valid.replace("Count: 0", "private\\nvalue"),
        valid.replace("Count: 0", "\\ud800"),
        valid.replace("increment", "UPPER"),
        valid.replace("increment", &"x".repeat(33)),
        valid.replace("[{", "[{\"id\":\"increment\",\"label\":\"duplicate\"},{"),
        valid.replace("\"count\":0", "\"count\":9007199254740992"),
    ] {
        assert!(WidgetSnapshot::parse(&text).is_err());
    }
    for version in ["1", "1.0", "1e0"] {
        assert!(
            WidgetSnapshot::parse(&valid.replace(
                "\"widgetVersion\":1",
                &format!("\"widgetVersion\":{version}")
            ))
            .is_ok()
        );
    }
    assert!(!format!("{:?}", WidgetSnapshot::parse(&valid).unwrap()).contains("Count"));
}

#[test]
fn exact_text_label_action_count_and_document_byte_limits_are_enforced() {
    let mut value: Value = serde_json::from_str(&snapshot(0)).unwrap();
    value["view"]["text"] = json!("字".repeat(1365) + "a");
    value["view"]["actions"][0]["id"] = json!("a".repeat(32));
    value["view"]["actions"][0]["label"] = json!("字".repeat(42) + "ab");
    assert!(WidgetSnapshot::parse(&value.to_string()).is_ok());
    for field in ["text", "label"] {
        let mut oversized = value.clone();
        let target = if field == "text" {
            &mut oversized["view"][field]
        } else {
            &mut oversized["view"]["actions"][0][field]
        };
        *target = json!(target.as_str().unwrap().to_owned() + "x");
        assert!(WidgetSnapshot::parse(&oversized.to_string()).is_err());
    }
    value["view"]["text"] = json!("");
    value["view"]["actions"] = json!(
        (0..10)
            .map(|i| json!({"id":format!("a{i}"),"label":"A"}))
            .collect::<Vec<_>>()
    );
    assert!(WidgetSnapshot::parse(&value.to_string()).is_ok());
    value["view"]["actions"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"eleventh","label":"A"}));
    assert!(WidgetSnapshot::parse(&value.to_string()).is_err());
    value = json!({"widgetVersion":1,"state":"","view":{"text":"","actions":[]}});
    let overhead = value.to_string().len();
    value["state"] = json!("x".repeat(MAX_JSON_BYTES - overhead));
    let exact = value.to_string();
    assert_eq!(exact.len(), MAX_JSON_BYTES);
    assert!(WidgetSnapshot::parse(&exact).is_ok());
    assert!(WidgetSnapshot::parse(&(exact + " ")).is_err());
}
