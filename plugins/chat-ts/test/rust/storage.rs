use super::*;
use crate::engine::{DispatchResult, PreparedSelectionDispatch, SelectionStep};
use crate::test_support::chat::chat_engine;

const CHAT: &str = "dev.ekdys.chat-ts";
const ALICE: &str = "user:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BOB: &str = "user:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn call(engine: &mut Engine, user: &str, command: Value) -> Value {
    let subject = crate::subjects::account_subject(user).unwrap();
    let id = engine.request_floor(&subject).unwrap() + 1;
    let input = json!({"version":1, "kind":"data", "id":id,
        "revision":engine.revision(), "inputRevision":engine.input_revision(),
        "action":"chat", "value":command.to_string()});
    let DispatchResult::Data(result) = engine.dispatch(&subject, &input.to_string()).unwrap()
    else {
        panic!("unexpected chat dispatch type");
    };
    serde_json::to_value(result).unwrap()
}

fn projection(result: &Value) -> Value {
    assert_eq!(result["operation"], "transform", "{result}");
    let mut value = parse_json(result["value"].as_str().unwrap()).unwrap();
    if let Some(body) = value.as_object_mut() {
        let mut count = 0;
        for key in ["accountNameRefs", "accountHistoryRefs"] {
            if let Some(refs) = body.remove(key) {
                let refs = refs.as_array().unwrap();
                count += refs.len();
                assert!(refs.iter().all(|id| {
                    id.as_str()
                        .and_then(ekdys_core::encoding::parse_user_id)
                        .is_some()
                }));
            }
        }
        assert!(count <= 20);
    }
    value
}

fn consent(engine: &mut Engine, a: &str, b: &str) {
    for (caller, operation, peer) in [(a, "invite", b), (b, "accept", a)] {
        assert_eq!(
            call(engine, caller, json!({"operation":operation,"peer":peer}))["status"],
            "committed"
        );
    }
}

#[test]
#[ignore = "requires the built chat artifacts and real worker"]
fn chat_history_remains_private_durable_and_bounded() {
    const MARKER: &str = "EKDYS_CHAT_RECORD_SYNTHETIC 你好";
    const CAROL: &str = "user:cccccccccccccccccccccccccccccccc";
    let fixture = Fixture::for_application(CHAT);
    let large = "你".repeat(128);
    let mut engine = chat_engine([ALICE, BOB]);
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();

    let history = json!({"operation":"history","peer":ALICE,"before":null});
    assert_eq!(
        call(&mut engine, BOB, history.clone())["status"],
        "rejected"
    );
    consent(&mut engine, ALICE, BOB);
    for sequence in 1..=32 {
        let result = call(
            &mut engine,
            ALICE,
            json!({"operation":"send","peer":BOB,
            "token":format!("{sequence:032x}"),"text":if sequence == 1 { MARKER } else { &large }}),
        );
        assert_eq!(result["status"], "committed", "{result}");
        let receipt = projection(&result);
        let sent_at = receipt["sentAt"].as_u64().filter(|time| *time > 0).unwrap();
        assert_eq!(
            receipt,
            json!({"status":"sent","sequence":sequence,"sentAt":sent_at})
        );
    }
    let distinct =
        json!({"operation":"send","peer":BOB,"token":format!("{:032x}",33),"text":"Full"});
    assert_eq!(
        projection(&call(&mut engine, ALICE, distinct))["status"],
        "full"
    );
    let retry = json!({"operation":"send","peer":BOB,"token":format!("{:032x}",1),"text":MARKER});
    let result = call(&mut engine, ALICE, retry);
    assert_eq!(result["status"], "read");
    assert_eq!(projection(&result)["sequence"], 1);
    assert_eq!(
        projection(&call(&mut engine, BOB, history.clone()))["nextBefore"],
        31
    );
    let search = |before, query: &str| json!({"operation":"search","peer":ALICE,"query":query,"before":before});
    let query = "你".repeat(32);
    let found = |sequence| json!({"sequence":sequence,"sender":ALICE,"text":large});
    for (before, matches, next) in [
        (None, vec![found(31), found(32)], Some(31)),
        (Some(31), vec![found(29), found(30)], Some(29)),
        (Some(3), vec![found(2)], None),
    ] {
        let result = call(&mut engine, BOB, search(before, &query));
        assert_eq!(
            result["status"], "read",
            "search before {before:?}: {result}"
        );
        assert_eq!(
            projection(&result),
            json!({"messages":matches,"nextBefore":next})
        );
    }
    for query in [
        "你".repeat(33),
        "\u{200b}".to_owned(),
        "\u{3164}".to_owned(),
        "\tmessage".to_owned(),
    ] {
        assert_eq!(
            call(&mut engine, BOB, search(None, &query))["status"],
            "rejected"
        );
    }
    assert_eq!(
        call(&mut engine, BOB, search(Some(34), &query))["status"],
        "rejected"
    );
    let unread = json!({"operation":"read_status","peer":ALICE});
    assert_eq!(
        projection(&call(&mut engine, BOB, unread.clone())),
        json!({"readThrough":0,"unreadCount":32,"lastReadByPeer":0})
    );
    let mark = call(
        &mut engine,
        BOB,
        json!({"operation":"mark_read","peer":ALICE,"through":32}),
    );
    assert_eq!(mark["status"], "committed");
    assert_eq!(
        projection(&mark),
        json!({"readThrough":32,"unreadCount":0,"lastReadByPeer":0})
    );
    engine.close().unwrap();
    fixture.assert_encrypted();
    let disk = fs::read(fixture.database()).unwrap();
    assert!(
        !disk
            .windows(MARKER.len())
            .any(|window| window == MARKER.as_bytes())
    );

    let mut unrelated = chat_engine([CAROL, BOB]);
    unrelated
        .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    assert_eq!(
        call(
            &mut unrelated,
            CAROL,
            json!({"operation":"history","peer":BOB,"before":null})
        )["status"],
        "rejected"
    );
    assert_eq!(
        call(
            &mut unrelated,
            CAROL,
            json!({"operation":"mark_read","peer":BOB,"through":32})
        )["status"],
        "rejected"
    );
    consent(&mut unrelated, BOB, CAROL);
    assert_eq!(
        projection(&call(
            &mut unrelated,
            CAROL,
            json!({"operation":"history","peer":BOB,"before":null})
        ))["messages"],
        json!([])
    );
    assert_eq!(
        projection(&call(
            &mut unrelated,
            BOB,
            json!({"operation":"read_status","peer":CAROL})
        )),
        json!({"readThrough":0,"unreadCount":0,"lastReadByPeer":0})
    );
    unrelated.close().unwrap();

    let mut reopened = chat_engine([ALICE, BOB]);
    reopened
        .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    let oldest = call(
        &mut reopened,
        BOB,
        json!({"operation":"history","peer":ALICE,"before":2}),
    );
    assert_eq!(
        projection(&oldest),
        json!({"messages":[{"sequence":1,"sender":ALICE,"text":MARKER}],"nextBefore":null})
    );
    assert_eq!(
        projection(&call(&mut reopened, BOB, unread.clone())),
        json!({"readThrough":32,"unreadCount":0,"lastReadByPeer":0})
    );
    assert_eq!(
        projection(&call(
            &mut reopened,
            ALICE,
            json!({"operation":"read_status","peer":BOB})
        )),
        json!({"readThrough":0,"unreadCount":0,"lastReadByPeer":32})
    );
    call(
        &mut reopened,
        BOB,
        json!({"operation":"leave","peer":ALICE}),
    );
    assert_eq!(call(&mut reopened, BOB, history)["status"], "rejected");
    assert_eq!(
        call(&mut reopened, BOB, search(None, "synthetic"))["status"],
        "rejected"
    );
    assert_eq!(call(&mut reopened, BOB, unread)["status"], "rejected");
    reopened.close().unwrap();
}

#[test]
#[ignore = "requires the built chat artifacts and real worker"]
fn chat_transform_rechecks_currentness_before_commit() {
    let fixture = Fixture::for_application(CHAT);
    let mut engine = chat_engine([ALICE, BOB]);
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    consent(&mut engine, ALICE, BOB);
    let send = json!({"operation":"send","peer":BOB,"token":"12345678901234567890123456789012","text":"Synthetic"});
    reject_after_evaluation(&mut engine, ALICE, &send);
    let history = call(
        &mut engine,
        BOB,
        json!({"operation":"history","peer":ALICE,"before":null}),
    );
    assert_eq!(projection(&history)["messages"], json!([]));
    assert_eq!(projection(&call(&mut engine, ALICE, send))["sequence"], 1);

    let saved = call(
        &mut engine,
        BOB,
        json!({"operation":"conversation_add","peer":ALICE}),
    );
    assert_eq!(saved["status"], "committed");
    let directory =
        json!({"operation":"conversation_list","after":null,"requests":true,"details":true});
    reject_after_evaluation(&mut engine, BOB, &directory);
    let deadline = Instant::now() + Duration::from_secs(3);
    let closed = AtomicBool::new(false);
    let control = RequestControl::new(&closed, deadline, &closed, deadline);
    let result = complete_after_evaluation(&mut engine, BOB, &directory, &control, |engine| {
        let pending = json!({"operation":"send","peer":BOB,"token":"22345678901234567890123456789012","text":"Second"});
        assert_eq!(call(engine, ALICE, pending)["status"], "committed");
    });
    assert_eq!(result["code"], "storage_revision_conflict");
    assert_eq!(
        projection(&call(&mut engine, BOB, directory))["entries"][0]["unreadCount"],
        2
    );
    let mark = json!({"operation":"mark_read","peer":ALICE,"through":2});
    reject_after_evaluation(&mut engine, BOB, &mark);
    let state = call(
        &mut engine,
        BOB,
        json!({"operation":"read_status","peer":ALICE}),
    );
    assert_eq!(
        projection(&state),
        json!({"readThrough":0,"unreadCount":2,"lastReadByPeer":0})
    );
    let marked = call(&mut engine, BOB, mark);
    assert_eq!(marked["status"], "committed");
    assert_eq!(projection(&marked)["unreadCount"], 0);

    let retract = json!({"operation":"retract","peer":BOB,"sequence":1});
    reject_after_evaluation(&mut engine, ALICE, &retract);
    let history = json!({"operation":"history","peer":ALICE,"before":null});
    assert_eq!(
        projection(&call(&mut engine, BOB, history.clone()))["messages"][0]["text"],
        "Synthetic"
    );
    assert_eq!(call(&mut engine, ALICE, retract)["status"], "committed");
    assert_eq!(
        projection(&call(&mut engine, BOB, history))["messages"],
        json!([{"sequence":1,"sender":ALICE,"text":null},{"sequence":2,"sender":ALICE,"text":"Second"}])
    );
    engine.close().unwrap();
}

#[test]
#[ignore = "requires the built chat artifacts and real worker"]
fn saved_conversations_are_private_bounded_and_paged() {
    let fixture = Fixture::for_application(CHAT);
    let mut engine = chat_engine([ALICE, BOB]);
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    let choices = |index, pinned| {
        let id = format!("{index:032x}");
        let (field, value) = if index <= 12 {
            ("group", id.clone())
        } else {
            ("peer", format!("user:{id}"))
        };
        let mut request = json!({"operation":"conversation_save","pinned":pinned,"muted":false});
        request[field] = value.clone().into();
        let mut expected = json!({"key":format!("{field}:{id}"),"pinned":pinned,"muted":false});
        expected[field] = value.into();
        (request, expected)
    };
    reject_after_evaluation(&mut engine, ALICE, &choices(1, false).0);
    let list = |after: Value| json!({"operation":"conversation_list","after":after});
    assert_eq!(
        projection(&call(&mut engine, ALICE, list(Value::Null))),
        json!({"entries":[],"nextAfter":null})
    );
    for index in (1..=24).rev() {
        let (request, expected) = choices(index, false);
        let result = call(&mut engine, ALICE, request);
        assert_eq!(
            result["status"], "committed",
            "saving conversation {index}: {result}"
        );
        assert_eq!(
            projection(&result),
            json!({"status":"saved","entry":expected})
        );
    }
    let full = call(&mut engine, ALICE, choices(25, false).0);
    assert_eq!(full["status"], "read");
    assert_eq!(projection(&full), json!({"status":"full"}));
    let edited = call(&mut engine, ALICE, choices(12, true).0);
    assert_eq!(edited["status"], "committed");

    let mut after = Value::Null;
    for page in 0..3 {
        let expected: Vec<_> = (page * 8 + 1..=page * 8 + 8)
            .map(|index| choices(index, index == 12).1)
            .collect();
        let result = projection(&call(&mut engine, ALICE, list(after)));
        assert_eq!(result["entries"], json!(expected));
        after = if page == 2 {
            Value::Null
        } else {
            expected.last().unwrap()["key"].clone()
        };
        assert_eq!(result["nextAfter"], after);
    }
    assert_eq!(
        projection(&call(&mut engine, BOB, list(Value::Null))),
        json!({"entries":[],"nextAfter":null})
    );
    let remove = json!({"operation":"conversation_remove","group":format!("{:032x}",1)});
    assert_eq!(call(&mut engine, ALICE, remove)["status"], "committed");
    assert_eq!(
        call(&mut engine, ALICE, choices(25, false).0)["status"],
        "committed"
    );
    engine.close().unwrap();
}

fn reject_after_evaluation(engine: &mut Engine, user: &str, command: &Value) {
    use std::cell::Cell;

    let changed = Cell::new(false);
    let check = || {
        if changed.get() {
            Err("fixture_identity_changed")
        } else {
            Ok(())
        }
    };
    let closed = AtomicBool::new(false);
    let shutdown = AtomicBool::new(false);
    let now = Instant::now();
    let control = RequestControl::new(
        &closed,
        now + Duration::from_secs(3),
        &shutdown,
        now + Duration::from_secs(1),
    )
    .with_commit(&check);
    let result = complete_after_evaluation(engine, user, command, &control, |_| changed.set(true));
    assert_eq!(result["code"], "fixture_identity_changed");
}

fn complete_after_evaluation(
    engine: &mut Engine,
    user: &str,
    command: &Value,
    control: &RequestControl<'_>,
    before_commit: impl FnOnce(&mut Engine),
) -> Value {
    let subject = crate::subjects::account_subject(user).unwrap();
    let id = engine.request_floor(&subject).unwrap() + 1;
    let raw = json!({"version":1,"kind":"data","id":id,"revision":engine.revision(),
        "inputRevision":engine.input_revision(),"action":"chat","value":command.to_string()});
    let PreparedSelectionDispatch::Selection {
        pending,
        job: Some(job),
    } = engine
        .prepare_selection_parsed(
            &subject,
            1,
            crate::engine::ParsedRequest::parse(&raw.to_string()),
            control,
            true,
        )
        .unwrap()
    else {
        panic!("chat selector missing")
    };
    let SelectionStep::Evaluation { pending, job } = engine
        .advance_prepared_selection(pending, Some(job.execute(&|| false)), Some(control))
        .unwrap()
    else {
        panic!("chat transform missing")
    };
    let (pending, job) = if command["details"] == true {
        let SelectionStep::Evaluation { pending, job } = engine
            .advance_prepared_selection(pending, Some(job.execute(&|| false)), Some(control))
            .unwrap()
        else {
            panic!("directory projection missing")
        };
        (pending, job)
    } else {
        (pending, job)
    };
    let evaluated = job.execute(&|| false);
    before_commit(engine);
    let SelectionStep::Complete(DispatchResult::Data(result)) = engine
        .advance_prepared_selection(pending, Some(evaluated), Some(control))
        .unwrap()
    else {
        panic!("chat result missing")
    };
    serde_json::to_value(result).unwrap()
}

#[test]
#[ignore = "requires the built chat artifacts and real worker"]
fn opening_a_direct_chat_rechecks_friendship_at_commit() {
    let fixture = Fixture::for_application(CHAT);
    let mut engine = chat_engine([ALICE, BOB]);
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    let friend_request = json!({"operation":"friend_request","peer":BOB});
    let request = call(&mut engine, ALICE, friend_request);
    assert_eq!(request["status"], "committed");
    let accept = json!({"operation":"friend_accept","peer":ALICE,
        "invitation":projection(&request)["invitation"]});
    assert_eq!(call(&mut engine, BOB, accept)["status"], "committed");

    let deadline = Instant::now() + Duration::from_secs(3);
    let closed = AtomicBool::new(false);
    let control = RequestControl::new(&closed, deadline, &closed, deadline);
    let open = json!({"operation":"open","peer":BOB});
    let result = complete_after_evaluation(&mut engine, ALICE, &open, &control, |engine| {
        let remove = json!({"operation":"friend_remove","peer":ALICE,
            "friendship":projection(&request)["invitation"]});
        assert_eq!(call(engine, BOB, remove)["status"], "committed");
    });
    assert_eq!(result["code"], "storage_revision_conflict");
    assert_eq!(call(&mut engine, ALICE, open)["status"], "rejected");
    let status = call(&mut engine, ALICE, json!({"operation":"status","peer":BOB}));
    assert_eq!(projection(&status)["status"], "none");
    engine.close().unwrap();
}

#[test]
#[ignore = "requires the built chat artifacts and real worker"]
fn group_creation_with_friends_commits_invitations_atomically() {
    const CAROL: &str = "user:cccccccccccccccccccccccccccccccc";
    const GROUP: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
    let fixture = Fixture::for_application(CHAT);
    let mut engine = chat_engine([ALICE, BOB]);
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    let invite = |peer| json!({"operation":"friend_request","peer":peer});
    let accept =
        |invitation| json!({"operation":"friend_accept","peer":ALICE,"invitation":invitation});
    let lookup = json!({"operation":"group_lookup","group":GROUP});
    let create = |invitees| json!({"operation":"group_create","group":GROUP,"name":"Project","invitees":invitees});
    let candidates = json!({"operation":"friend_list","after":null,"status":"friend"});

    assert_eq!(call(&mut engine, ALICE, invite(BOB))["status"], "committed");
    assert_eq!(call(&mut engine, BOB, accept(1))["status"], "committed");
    assert_eq!(
        call(&mut engine, ALICE, invite(CAROL))["status"],
        "committed"
    );
    assert_eq!(
        projection(&call(&mut engine, ALICE, candidates.clone())),
        json!({"entries":[{"peer":BOB,"status":"friend","friendship":1}],"nextAfter":null})
    );
    for invalid in [
        json!([BOB, CAROL]),
        json!([BOB, BOB]),
        json!([ALICE]),
        json!([]),
        Value::Null,
    ] {
        assert_eq!(
            call(&mut engine, ALICE, create(invalid))["status"],
            "rejected"
        );
        assert_eq!(
            call(&mut engine, ALICE, lookup.clone())["status"],
            "rejected"
        );
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    let closed = AtomicBool::new(false);
    let control = RequestControl::new(&closed, deadline, &closed, deadline);
    let stale = complete_after_evaluation(
        &mut engine,
        ALICE,
        &create(json!([BOB])),
        &control,
        |engine| {
            let remove = json!({"operation":"friend_remove","peer":ALICE,"friendship":1});
            assert_eq!(call(engine, BOB, remove)["status"], "committed");
        },
    );
    assert_eq!(stale["code"], "storage_revision_conflict");
    assert_eq!(
        call(&mut engine, ALICE, lookup.clone())["status"],
        "rejected"
    );
    assert_eq!(call(&mut engine, ALICE, invite(BOB))["status"], "committed");
    assert_eq!(call(&mut engine, BOB, accept(3))["status"], "committed");
    engine.close().unwrap();

    let mut engine = chat_engine([ALICE, CAROL]);
    engine
        .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    assert_eq!(call(&mut engine, CAROL, accept(2))["status"], "committed");
    let create = create(json!([BOB, CAROL]));
    let receipt = call(&mut engine, ALICE, create.clone());
    assert_eq!(receipt["status"], "committed");
    assert_eq!(
        projection(&receipt)["invites"],
        json!([{"peer":BOB,"invitation":1},{"peer":CAROL,"invitation":2}])
    );
    assert_eq!(
        projection(&call(&mut engine, CAROL, lookup.clone())),
        json!({"status":"invited","name":"Project","invitation":2})
    );
    let join = json!({"operation":"group_accept","group":GROUP,"invitation":2});
    assert_eq!(call(&mut engine, CAROL, join)["status"], "committed");
    assert_eq!(call(&mut engine, ALICE, create)["status"], "rejected");
    let pending = json!({"operation":"group_pending","group":GROUP,"after":0});
    assert_eq!(
        projection(&call(&mut engine, ALICE, pending)),
        json!({"joinRequestsEnabled":false,"entries":[{"peer":BOB,"status":"invited","invitation":1}],"nextAfter":null})
    );
    assert_eq!(
        projection(&call(&mut engine, CAROL, lookup))["role"],
        "member"
    );
    engine.close().unwrap();
    fixture.assert_encrypted();
}

#[test]
#[ignore = "requires the built chat artifacts and real worker"]
fn group_lookup_only_delivers_current_discoverable_details() {
    const GROUP: &str = "dddddddddddddddddddddddddddddddd";
    let fixture = Fixture::for_application(CHAT);
    let mut engine = chat_engine([ALICE, BOB]);
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    let lookup = json!({"operation":"group_lookup","group":GROUP});
    let settings =
        |enabled| json!({"operation":"group_join_settings","group":GROUP,"enabled":enabled});
    let create = json!({"operation":"group_create","group":GROUP,"name":"Test group"});
    let missing = call(&mut engine, BOB, lookup.clone());
    assert_eq!(missing["status"], "rejected");
    assert!(missing.get("revision").is_none() && missing.get("value").is_none());
    let assert_unavailable = |engine: &mut Engine| {
        let mut response = call(engine, BOB, lookup.clone());
        response["id"] = missing["id"].clone();
        assert_eq!(response, missing);
    };
    assert_eq!(call(&mut engine, ALICE, create)["status"], "committed");
    assert_unavailable(&mut engine);
    let owner = call(&mut engine, ALICE, lookup.clone());
    assert_eq!(owner["status"], "read");
    assert_eq!(
        projection(&owner),
        json!({"status":"member","name":"Test group","role":"owner"})
    );
    assert_eq!(
        call(
            &mut engine,
            ALICE,
            json!({"operation":"group_invite","group":GROUP,"peer":BOB})
        )["status"],
        "committed"
    );
    assert_eq!(
        projection(&call(&mut engine, BOB, lookup.clone())),
        json!({"status":"invited","name":"Test group","invitation":1})
    );
    assert_eq!(
        call(
            &mut engine,
            ALICE,
            json!({"operation":"group_cancel","group":GROUP,"peer":BOB,"invitation":1})
        )["status"],
        "committed"
    );
    assert_unavailable(&mut engine);
    assert_eq!(
        call(&mut engine, ALICE, settings(true))["status"],
        "committed"
    );
    let extra = json!({"operation":"group_lookup","group":GROUP,"peer":ALICE});
    assert_eq!(call(&mut engine, BOB, extra)["status"], "rejected");
    assert_eq!(
        projection(&call(&mut engine, BOB, lookup.clone())),
        json!({"status":"available","name":"Test group"})
    );
    let request = json!({"operation":"group_join_request","group":GROUP});
    assert_eq!(call(&mut engine, BOB, request)["status"], "committed");
    assert_eq!(
        projection(&call(&mut engine, BOB, lookup.clone())),
        json!({"status":"requested","name":"Test group","invitation":2})
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    let closed = AtomicBool::new(false);
    let control = RequestControl::new(&closed, deadline, &closed, deadline);
    let stale = complete_after_evaluation(&mut engine, BOB, &lookup, &control, |engine| {
        assert_eq!(call(engine, ALICE, settings(false))["status"], "committed");
    });
    assert_eq!(stale["code"], "storage_revision_conflict");
    assert!(stale.get("revision").is_none() && stale.get("value").is_none());
    assert_unavailable(&mut engine);
    let disband = json!({"operation":"group_disband","group":GROUP});
    assert_eq!(call(&mut engine, ALICE, disband)["status"], "committed");
    assert_unavailable(&mut engine);
    engine.close().unwrap();
}

#[test]
#[ignore = "requires the built chat artifacts and real worker"]
fn group_membership_limits_history_and_owner_rights_across_restart() {
    const CAROL: &str = "user:cccccccccccccccccccccccccccccccc";
    const GROUP: &str = "dddddddddddddddddddddddddddddddd";
    let fixture = Fixture::for_application(CHAT);
    let mut engine = chat_engine([ALICE, BOB]);
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();

    let status = json!({"operation":"group_status","group":GROUP});
    let history = json!({"operation":"history","group":GROUP,"before":null});
    let join =
        |invitation| json!({"operation":"group_accept","group":GROUP,"invitation":invitation});
    let invite = |peer| json!({"operation":"group_invite","group":GROUP,"peer":peer});
    let send = |token: u32, text| json!({"operation":"send","group":GROUP,"token":format!("{token:032x}"),"text":text});
    let create = json!({"operation":"group_create","group":GROUP,"name":"Test group"});
    assert_eq!(
        projection(&call(&mut engine, ALICE, create.clone()))["role"],
        "owner"
    );
    assert_eq!(
        call(&mut engine, ALICE, send(1, "Before Bob"))["status"],
        "committed"
    );
    assert_eq!(
        projection(&call(&mut engine, ALICE, invite(BOB)))["invitation"],
        1
    );
    assert_eq!(call(&mut engine, BOB, join(1))["status"], "committed");
    assert_eq!(
        call(&mut engine, BOB, send(1, "Before Carol"))["status"],
        "committed"
    );
    let promote = json!({"operation":"group_role","group":GROUP,"peer":BOB,"expectedRole":"member","role":"admin"});
    reject_after_evaluation(&mut engine, ALICE, &promote);
    assert_eq!(call(&mut engine, BOB, invite(CAROL))["status"], "rejected");
    assert_eq!(call(&mut engine, ALICE, promote)["status"], "committed");
    assert_eq!(
        projection(&call(&mut engine, BOB, invite(CAROL)))["invitation"],
        2
    );
    engine.close().unwrap();

    let mut engine = chat_engine([BOB, CAROL]);
    engine
        .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    assert_eq!(
        projection(&call(&mut engine, CAROL, status.clone()))["status"],
        "invited"
    );
    assert_eq!(
        call(&mut engine, CAROL, history.clone())["status"],
        "rejected"
    );
    assert_eq!(call(&mut engine, CAROL, join(2))["status"], "committed");
    assert_eq!(
        projection(&call(&mut engine, CAROL, history.clone()))["messages"],
        json!([])
    );
    assert_eq!(
        projection(&call(&mut engine, CAROL, send(1, "After joining")))["sequence"],
        3
    );
    assert_eq!(
        projection(&call(&mut engine, BOB, history.clone()))["messages"],
        json!([
            {"sequence":2,"sender":BOB,"text":"Before Carol"},
            {"sequence":3,"sender":CAROL,"text":"After joining"},
        ])
    );
    let remove = |peer| json!({"operation":"group_remove","group":GROUP,"peer":peer,"expectedRole":"member"});
    assert_eq!(call(&mut engine, BOB, remove(ALICE))["status"], "rejected");
    assert_eq!(call(&mut engine, BOB, remove(CAROL))["status"], "committed");
    assert_eq!(
        call(&mut engine, CAROL, history.clone())["status"],
        "rejected"
    );
    assert_eq!(
        projection(&call(&mut engine, BOB, invite(CAROL)))["invitation"],
        3
    );
    assert_eq!(call(&mut engine, CAROL, join(3))["status"], "committed");
    engine.close().unwrap();

    let mut engine = chat_engine([ALICE, CAROL]);
    engine
        .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    assert_eq!(
        projection(&call(&mut engine, CAROL, history.clone()))["messages"],
        json!([])
    );
    let transfer =
        json!({"operation":"group_transfer","group":GROUP,"peer":CAROL,"expectedRole":"member"});
    assert_eq!(call(&mut engine, ALICE, transfer)["status"], "committed");
    assert_eq!(
        projection(&call(&mut engine, CAROL, status.clone()))["role"],
        "owner"
    );
    assert_eq!(
        call(
            &mut engine,
            ALICE,
            json!({"operation":"group_leave","group":GROUP})
        )["status"],
        "committed"
    );
    assert_eq!(call(&mut engine, ALICE, history)["status"], "rejected");
    assert_eq!(
        call(
            &mut engine,
            CAROL,
            json!({"operation":"group_disband","group":GROUP})
        )["status"],
        "committed"
    );
    assert_eq!(call(&mut engine, CAROL, status)["status"], "rejected");
    assert_eq!(call(&mut engine, ALICE, create)["status"], "rejected");
    engine.close().unwrap();
    fixture.assert_encrypted();
}

#[test]
#[ignore = "requires the built chat artifacts and real worker"]
fn friends_paginate_only_the_callers_edges_and_bound_pending_requests() {
    let fixture = Fixture::for_application(CHAT);
    let mut engine = chat_engine([ALICE, BOB]);
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    let caller_list = |after| json!({"operation":"friend_list","after":after});
    for index in 1..=8 {
        let peer = format!("user:{index:032x}");
        let result = call(
            &mut engine,
            ALICE,
            json!({"operation":"friend_request","peer":peer}),
        );
        assert_eq!(result["status"], "committed");
    }
    let result = call(
        &mut engine,
        ALICE,
        json!({"operation":"friend_request","peer":BOB}),
    );
    assert_eq!(result["status"], "read");
    assert_eq!(projection(&result)["status"], "full");
    assert_eq!(
        projection(&call(&mut engine, BOB, caller_list(Value::Null))),
        json!({"entries":[],"nextAfter":null})
    );
    engine.close().unwrap();

    for index in 9..=13 {
        let peer = format!("user:{index:032x}");
        let mut engine = chat_engine([ALICE, &peer]);
        engine
            .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
            .unwrap();
        let result = call(
            &mut engine,
            &peer,
            json!({"operation":"friend_request","peer":ALICE}),
        );
        assert_eq!(result["status"], "committed");
        engine.close().unwrap();
    }

    let mut engine = chat_engine([ALICE, BOB]);
    engine
        .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    let first = projection(&call(&mut engine, ALICE, caller_list(Value::Null)));
    let entries = first["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 12);
    for (index, entry) in entries.iter().enumerate() {
        assert_eq!(entry["peer"], format!("user:{:032x}", index + 1));
        assert_eq!(
            entry["status"],
            if index < 8 { "outgoing" } else { "incoming" }
        );
    }
    assert_eq!(first["nextAfter"], entries[11]["peer"]);
    let last = projection(&call(
        &mut engine,
        ALICE,
        caller_list(first["nextAfter"].clone()),
    ));
    assert_eq!(
        last,
        json!({"entries":[{"peer":format!("user:{:032x}",13),"status":"incoming","invitation":13}],"nextAfter":null})
    );
    for (status, range) in [("incoming", 9..=13), ("outgoing", 1..=8)] {
        let expected: Vec<_> = range
            .map(|id| json!({"peer":format!("user:{id:032x}"),"status":status,"invitation":id}))
            .collect();
        let query = json!({"operation":"friend_list","after":null,"status":status});
        assert_eq!(
            projection(&call(&mut engine, ALICE, query.clone())),
            json!({"entries":expected,"nextAfter":null})
        );
        assert_eq!(
            projection(&call(&mut engine, BOB, query)),
            json!({"entries":[],"nextAfter":null})
        );
    }
    let count = json!({"operation":"friend_request_count"});
    assert_eq!(
        projection(&call(&mut engine, ALICE, count.clone())),
        json!({"incoming":5})
    );
    assert_eq!(
        projection(&call(&mut engine, BOB, count)),
        json!({"incoming":0})
    );
    engine.close().unwrap();
    fixture.assert_encrypted();
}

#[test]
#[ignore = "requires the built chat artifacts and real worker"]
fn chat_moderation_survives_restart_and_blocks_stale_send() {
    let fixture = Fixture::for_application(CHAT);
    let mut engine = chat_engine([ALICE, BOB]);
    engine
        .create_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    consent(&mut engine, ALICE, BOB);

    let closed = AtomicBool::new(false);
    let deadline = Instant::now() + Duration::from_secs(3);
    let control = RequestControl::new(&closed, deadline, &closed, deadline);
    let send = json!({"operation":"send","peer":BOB,"token":"12345678901234567890123456789012","text":"Ｓｐａｍ"});
    let caller = crate::subjects::account_subject(ALICE).unwrap();
    let id = engine.request_floor(&caller).unwrap() + 1;
    let packet = json!({"version":1,"kind":"data","id":id,"revision":engine.revision(),
        "inputRevision":engine.input_revision(),"action":"chat","value":send.to_string()});
    let PreparedSelectionDispatch::Selection {
        pending,
        job: Some(job),
    } = engine
        .prepare_selection_parsed(
            &caller,
            1,
            crate::engine::ParsedRequest::parse(&packet.to_string()),
            &control,
            true,
        )
        .unwrap()
    else {
        panic!("chat selector missing")
    };
    let SelectionStep::Evaluation { pending, job } = engine
        .advance_prepared_selection(pending, Some(job.execute(&|| false)), Some(&control))
        .unwrap()
    else {
        panic!("chat transform missing")
    };
    let pending_result = job.execute(&|| false);

    let manage = |engine: &mut Engine, command: Value| {
        let deadline = Instant::now() + Duration::from_secs(3);
        let control = RequestControl::new(&closed, deadline, &closed, deadline);
        let result = engine
            .manage_plugin(CHAT, None, None, command.to_string(), &control)
            .unwrap();
        serde_json::to_value(result).unwrap()
    };
    let describe = |engine: &mut Engine, locale: &str| {
        let before = engine.metrics().application_execution.count;
        let result = manage(engine, json!({"operation":"describe","locale":locale}));
        assert_eq!(engine.metrics().application_execution.count, before + 1);
        assert_eq!(result["status"], "read");
        assert_eq!(result["operation"], "describe");
        assert_eq!(result["revision"], Value::Null);
        parse_json(result["value"].as_str().unwrap()).unwrap()
    };
    let en = describe(&mut engine, "en");
    let zh = describe(&mut engine, "zh");
    assert_eq!(en["title"], "Chat administration");
    assert_eq!(zh["title"], "聊天管理");
    let word = zh["operations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|op| op["id"] == "word_add")
        .unwrap();
    assert_eq!(word["label"], "添加屏蔽词");
    assert_eq!(word["field"], "词语");
    let directory = |result: Value| {
        assert_eq!(result["operation"], "directory");
        parse_json(result["value"].as_str().unwrap()).unwrap()
    };
    assert_eq!(
        directory(manage(&mut engine, json!({"operation":"account_list"}))),
        json!({"entries":[ALICE,BOB],"nextAfter":null})
    );
    assert_eq!(
        directory(manage(&mut engine, json!({"operation":"group_list"}))),
        json!({"entries":[],"nextAfter":null})
    );

    assert_eq!(describe(&mut engine, "fr"), en);
    assert_eq!(
        projection(&manage(
            &mut engine,
            json!({"operation":"word_add","value":"SPAM"})
        )),
        json!({"status":"updated"})
    );
    let SelectionStep::Complete(DispatchResult::Data(rejected)) = engine
        .advance_prepared_selection(pending, Some(pending_result), Some(&control))
        .unwrap()
    else {
        panic!("stale policy accepted")
    };
    assert_eq!(
        serde_json::to_value(rejected).unwrap()["code"],
        "storage_revision_conflict"
    );
    let masked = call(&mut engine, ALICE, send.clone());
    assert_eq!(masked["status"], "committed");
    let receipt = projection(&masked);
    assert_eq!(receipt["status"], "sent");
    assert_eq!(receipt["sequence"], 1);
    assert_eq!(receipt["text"], "****");
    assert_eq!(
        call(
            &mut engine,
            ALICE,
            json!({"operation":"word_remove","value":"spam"})
        )["status"],
        "rejected"
    );
    assert_eq!(
        projection(&manage(
            &mut engine,
            json!({"operation":"mute","value":BOB})
        )),
        json!({"status":"updated"})
    );
    engine.close().unwrap();
    fixture.assert_encrypted();

    let mut engine = chat_engine([ALICE, BOB]);
    engine
        .open_storage(&fixture.database(), fixture.key(), fixture.context.clone())
        .unwrap();
    assert_eq!(
        projection(&manage(&mut engine, json!({"operation":"policy"}))),
        json!({"terms":["spam"],"muted":[BOB],"retractMinutes":5,
            "formats":["png","txt","csv","json","m4a","mp4","jpeg"],"maxCount":4})
    );
    let history = json!({"operation":"history","peer":ALICE,"before":null});
    let persisted = projection(&call(&mut engine, BOB, history.clone()));
    assert_eq!(persisted["messages"].as_array().unwrap().len(), 1);
    assert_eq!(persisted["messages"][0]["text"], "****");
    let group = "dddddddddddddddddddddddddddddddd";
    assert_eq!(
        call(
            &mut engine,
            ALICE,
            json!({"operation":"group_create","group":group,"name":"Moderation"})
        )["status"],
        "committed"
    );
    assert_eq!(
        call(
            &mut engine,
            ALICE,
            json!({"operation":"group_invite","group":group,"peer":BOB})
        )["status"],
        "committed"
    );
    assert_eq!(
        call(
            &mut engine,
            BOB,
            json!({"operation":"group_accept","group":group,"invitation":1})
        )["status"],
        "committed"
    );
    assert_eq!(
        directory(manage(&mut engine, json!({"operation":"group_list"}))),
        json!({"entries":[format!("group:{group}")],"nextAfter":null})
    );
    for op in ["group_list", "account_list"] {
        assert_eq!(
            call(&mut engine, BOB, json!({"operation":op}))["status"],
            "rejected"
        );
    }
    let group_send = json!({"operation":"send","group":group,"token":"12345678901234567890123456789012","text":"Allowed text"});
    assert_eq!(
        projection(&call(&mut engine, BOB, group_send.clone()))["status"],
        "muted"
    );
    assert_eq!(
        projection(&manage(
            &mut engine,
            json!({"operation":"unmute","value":BOB})
        ))["status"],
        "updated"
    );
    assert_eq!(call(&mut engine, BOB, group_send)["status"], "committed");
    assert_eq!(
        projection(&manage(
            &mut engine,
            json!({"operation":"group_status","value":group})
        ))["status"],
        "active"
    );
    assert_eq!(
        projection(&manage(
            &mut engine,
            json!({"operation":"group_disband","value":group})
        ))["status"],
        "disbanded"
    );
    assert_eq!(
        call(
            &mut engine,
            BOB,
            json!({"operation":"history","group":group,"before":null})
        )["status"],
        "rejected"
    );
    assert_eq!(
        projection(&manage(
            &mut engine,
            json!({"operation":"word_remove","value":"spam"})
        ))["status"],
        "updated"
    );
    let mut unmasked = send;
    unmasked["token"] = json!("12345678901234567890123456789013");
    assert_eq!(call(&mut engine, ALICE, unmasked)["status"], "committed");
    let messages = projection(&call(&mut engine, BOB, history));
    assert_eq!(messages["messages"][0]["text"], "****");
    assert_eq!(messages["messages"][1]["text"], "Ｓｐａｍ");
    engine.close().unwrap();
}
