use super::*;
use std::{fs, path::PathBuf};

struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("ekdys-log-{}-{name}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn open(&self, pages: u64) -> Journal {
        Journal::open(
            &self.0.join("admin"),
            log_key(&[7; 32]),
            &[8; 32],
            "admin",
            NonZeroU64::new(pages).unwrap(),
        )
        .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn event(generation: u64) -> Value {
    json!({"source":"service","level":"warn","action":"restart","generation":generation,"result":"rejected",
           "code":"management_service_stopped","at":1797600000000_u64})
}

#[test]
fn an_oversized_event_never_creates_an_unreadable_page_or_sequence_gap() {
    let fixture = Fixture::new("oversized");
    let mut journal = fixture.open(2);
    let mut large = event(0);
    large["action"] = "x".repeat(MAX_BYTES).into();
    assert_eq!(journal.append(large.clone()), Err(UNAVAILABLE));
    journal.append(event(1)).unwrap();
    assert_eq!(journal.append(large), Err(UNAVAILABLE));
    journal.append(event(2)).unwrap();
    let data = journal.read(1).unwrap().1;
    assert_eq!(data.sequence, 2);
    assert_eq!(journal.last, 1);
}

#[test]
fn pages_survive_restart_and_remain_stable_during_new_writes() {
    let fixture = Fixture::new("restart");
    let mut journal = fixture.open(10);
    let latest = LogPage::default();
    assert_eq!(
        journal.query(
            latest.clone(),
            Instant::now() + std::time::Duration::from_secs(5)
        )["page"],
        0
    );
    for i in 1..=90 {
        journal.append(event(i)).unwrap();
    }
    assert!(
        Journal::open(
            &fixture.0.join("admin"),
            log_key(&[7; 32]),
            &[8; 32],
            "admin",
            NonZeroU64::MIN
        )
        .is_err()
    );
    journal.close().unwrap();
    let mut journal = fixture.open(10);
    let mut query = latest;
    let mut generations = Vec::new();
    loop {
        let reply = journal.query(query, Instant::now() + std::time::Duration::from_secs(5));
        management::response(&[0; 32], &reply, MAX_BYTES).unwrap();
        generations.extend(
            reply["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row["generation"].as_u64().unwrap()),
        );
        if reply["more"] == false {
            break;
        }
        journal.append(event(100)).unwrap();
        query = LogPage {
            before: NonZeroU64::new(reply["page"].as_u64().unwrap()),
            ..Default::default()
        };
    }
    assert_eq!(generations, (1..=90).rev().collect::<Vec<_>>());
    journal.close().unwrap();
    assert!(
        Journal::open(
            &fixture.0.join("admin"),
            log_key(&[7; 32]),
            &[9; 32],
            "admin",
            NonZeroU64::MIN
        )
        .is_err()
    );
}

#[test]
fn rotation_expires_cursors_and_damaged_pages_are_preserved() {
    let fixture = Fixture::new("rotate");
    let mut journal = fixture.open(2);
    for i in 1..=100 {
        journal.append(event(i)).unwrap();
    }
    let dir = fixture.0.join("admin.logs");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    let expired = LogPage {
        before: NonZeroU64::new(2),
        ..Default::default()
    };
    assert_eq!(
        journal.query(expired, Instant::now() + std::time::Duration::from_secs(5))["code"],
        "management_log_expired"
    );
    let path = dir.join(format!("{}.enc", journal.last));
    let mut sealed = fs::read_to_string(&path).unwrap();
    assert!(!sealed.contains("restart"));
    sealed.replace_range(..1, if sealed.starts_with('0') { "1" } else { "0" });
    fs::write(&path, &sealed).unwrap();
    journal.record(event(101));
    assert!(journal.write_failed);
    assert_eq!(
        journal.query(
            LogPage::default(),
            Instant::now() + std::time::Duration::from_secs(5)
        )["code"],
        UNAVAILABLE
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), sealed);
}

#[test]
fn rotation_recovers_after_the_oldest_page_becomes_readable_again() {
    let fixture = Fixture::new("rotation-recovery");
    let mut journal = fixture.open(2);
    let mut large = event(0);
    large["action"] = "x".repeat(MAX_BYTES / 2).into();
    journal.append(large.clone()).unwrap();
    journal.append(large.clone()).unwrap();
    let oldest = fixture.0.join("admin.logs/1.enc");
    let sealed = fs::read(&oldest).unwrap();
    fs::write(&oldest, b"damaged").unwrap();
    journal.record(large.clone());
    assert!(journal.write_failed);
    assert_eq!((journal.first, journal.last), (1, 3));
    journal.record(large.clone());
    assert_eq!((journal.first, journal.last), (1, 3));
    assert_eq!(fs::read(&oldest).unwrap(), b"damaged");
    fs::write(&oldest, sealed).unwrap();
    journal.append(large).unwrap();
    assert_eq!((journal.first, journal.last), (3, 4));
    assert_eq!(journal.read(4).unwrap().1.entries[0]["id"], "4.1");
    assert!(journal.write_failed, "a missed event must remain visible");
}

#[test]
fn cleanup_matches_time_and_level_rechecks_preview_and_never_reuses_ids() {
    let fixture = Fixture::new("cleanup");
    let mut journal = fixture.open(10);
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    let mut info = event(0);
    info["level"] = "info".into();
    journal.append(info).unwrap();
    journal.append(event(1)).unwrap();
    let mut later = event(2);
    later["at"] = 1797600000001_u64.into();
    journal.append(later).unwrap();
    let filter = management::LogFilter {
        from: Some(1797600000000),
        until: Some(1797600000001),
        level: Some(management::LogLevel::Warn),
        query: "RESTART".into(),
    };
    let first = journal.cleanup(&filter, None, deadline, &|| Ok(()));
    assert_eq!(first["count"], 1);
    journal.append(event(3)).unwrap();
    let apply = |journal: &mut Journal, review: &Value| {
        journal.cleanup(&filter, review["review"].as_str(), deadline, &|| Ok(()))
    };
    assert_eq!(
        apply(&mut journal, &first)["code"],
        "management_log_changed"
    );
    let latest = journal.cleanup(&filter, None, deadline, &|| Ok(()));
    let watch = LogPage {
        revision: Some(journal.revision),
        ..Default::default()
    };
    assert_eq!(
        journal.query(watch.clone(), deadline),
        json!({"state":"logs-current"})
    );
    let mut different = filter.clone();
    different.query.clear();
    assert_eq!(
        journal.cleanup(&different, latest["review"].as_str(), deadline, &|| Ok(()))["code"],
        "management_log_changed"
    );
    assert_eq!(apply(&mut journal, &latest)["removed"], 2);
    assert_eq!(journal.query(watch, deadline)["state"], "logs");
    journal.append(event(4)).unwrap();
    let rows = journal.query(LogPage::default(), deadline);
    assert_eq!(rows["entries"][0]["id"], "1.5");
    assert_eq!(rows["entries"].as_array().unwrap().len(), 3);
    assert_eq!(rows["entries"][1]["generation"], 2);
    assert_eq!(rows["entries"][2]["generation"], 0);
}

#[test]
fn exact_search_and_full_cleanup_preserve_the_last_sequence() {
    let fixture = Fixture::new("exact");
    let mut journal = fixture.open(10);
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    for i in 1..=60 {
        journal.append(event(i)).unwrap();
    }
    let mut request = LogPage::default();
    request.filter.query = "#1.1".into();
    let result = journal.query(request.clone(), deadline);
    assert_eq!(result["entries"].as_array().unwrap().len(), 1);
    assert_eq!(result["entries"][0]["id"], "1.1");
    assert_eq!(result["more"], false);
    request.filter.query = format!("#{}.1", journal.last);
    assert_eq!(journal.query(request.clone(), deadline)["more"], false);
    request.filter.query = "#".into();
    assert_eq!(
        journal.cleanup(&request.filter, None, deadline, &|| Ok(()))["count"],
        0
    );
    let all = management::LogFilter::default();
    let review = journal.cleanup(&all, None, deadline, &|| Ok(()));
    let next = journal.read(journal.last).unwrap().1.sequence + 1;
    assert_eq!(
        journal.cleanup(&all, review["review"].as_str(), deadline, &|| Ok(()))["removed"],
        60
    );
    assert_eq!(journal.first, journal.last);
    journal.close().unwrap();
    let mut reopened = fixture.open(10);
    reopened.append(event(61)).unwrap();
    let reply = reopened.query(LogPage::default(), deadline);
    assert_eq!(
        reply["entries"][0]["id"],
        format!("{}.{next}", journal.last)
    );
    assert_eq!(reply["more"], false);
}

#[test]
fn lowering_retention_prunes_only_after_a_successful_append() {
    let fixture = Fixture::new("retention");
    let mut journal = fixture.open(10);
    for i in 1..=70 {
        journal.append(event(i)).unwrap();
    }
    journal.close().unwrap();
    let mut reopened = fixture.open(1);
    assert!(reopened.first < reopened.last);
    reopened.append(event(71)).unwrap();
    assert_eq!(reopened.first, reopened.last);
    assert_eq!(
        fs::read_dir(fixture.0.join("admin.logs")).unwrap().count(),
        1
    );
    assert_eq!(
        reopened
            .read(reopened.last)
            .unwrap()
            .1
            .entries
            .last()
            .unwrap()["generation"],
        71
    );
}

#[test]
fn interrupted_cleanup_reports_only_confirmed_removals() {
    let fixture = Fixture::new("interrupted");
    let mut journal = fixture.open(10);
    for i in 1..=60 {
        journal.append(event(i)).unwrap();
    }
    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    let filter = management::LogFilter::default();
    let review = journal.cleanup(&filter, None, deadline, &|| Ok(()));
    let first_count = journal.read(1).unwrap().1.entries.len();
    let authorized = std::cell::Cell::new(true);
    let result = journal.cleanup(&filter, review["review"].as_str(), deadline, &|| {
        authorized
            .replace(false)
            .then_some(())
            .ok_or("account_session_expired")
    });
    assert_eq!(result["state"], "partial");
    assert_eq!(result["removed"], first_count);
    journal.close().unwrap();
    let mut reopened = fixture.open(10);
    assert_eq!(
        reopened.cleanup(&filter, None, deadline, &|| Ok(()))["count"],
        60 - first_count
    );
}
