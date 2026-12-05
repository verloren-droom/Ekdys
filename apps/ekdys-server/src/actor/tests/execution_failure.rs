use super::*;

#[test]
fn failed_child_reap_stops_actor_and_closes_connections_before_next_admission() {
    for stage in ["application", "extension", "invocation"] {
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&calls);
        let (entered, started) = mpsc::sync_channel(1);
        let (release, released) = mpsc::sync_channel(1);
        let released = Mutex::new(released);
        let app = admitted_package(
            include_str!("../../../../../tests/fixtures/plugins/chat-ts/plugin.json"),
            APPLICATION_SOURCE,
        );
        let engine = crate::test_support::engine(
            app,
            Some(synthetic_extension()),
            Duration::from_secs(60),
            Arc::new(move |source, raw, _, _| {
                observed.fetch_add(1, Ordering::SeqCst);
                let input = parse_json(raw).unwrap();
                let kind = input["event"]["kind"].as_str();
                if (stage == "application" && kind == Some("input"))
                    || (stage == "extension" && source.source != APPLICATION_SOURCE)
                    || (stage == "invocation" && kind == Some("invoke"))
                {
                    entered.send(()).unwrap();
                    released.lock().unwrap().recv_timeout(WAIT).unwrap();
                    return Err("worker_cleanup_failed".into());
                }
                Ok(if source.source == APPLICATION_SOURCE {
                    json!({"eventVersion":1,"state":null,"view":{"inputBinding":"declaration","text":"Synthetic",
                        "input":{"id":"send","label":"Send","maxBytes":512},"items":[]},
                        "events":if input["event"].is_null() {json!([])} else {json!([{"topic":"changed","payload":null}])}}).to_string()
                } else {
                    json!({"eventVersion":1,"invocation":{"action":"send","value":"synthetic reply"}}).to_string()
                })
            }),
            crate::test_support::subject_ids(),
        )
        .unwrap();
        let mut actor = RunningActor::new(engine, release);
        let (messages, closed) = actor.connect(1, 1);
        receive(&messages);
        actor.send(input(1, 1, 1, 1, "first request"));
        started.recv_timeout(WAIT).unwrap();
        actor.release_evaluation.send(()).unwrap();
        let owner = actor.owner.take().unwrap();
        let deadline = Instant::now() + WAIT;
        while !owner.is_finished() {
            assert!(
                Instant::now() < deadline,
                "fatal execution did not reach actor exit"
            );
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(owner.join().unwrap(), Err("worker_cleanup_failed"));
        assert!(actor.shutdown.load(Ordering::Acquire));
        assert!(closed.load(Ordering::Acquire));
        assert!(
            actor
                .input
                .try_send(input(1, 1, 2, 1, "no new admission"))
                .is_err()
        );
        assert_eq!(
            calls.load(Ordering::SeqCst),
            match stage {
                "application" => 2,
                "extension" => 3,
                _ => 4,
            }
        );
        drop(messages);
        assert_eq!(actor.actor_metrics.snapshot().depth, 0);
        assert_eq!(actor.outbound_metrics.snapshot().active_queues, 0);
    }
}
