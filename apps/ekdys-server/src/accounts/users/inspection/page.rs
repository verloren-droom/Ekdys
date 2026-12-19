//! Select the next management page from one authenticated directory snapshot.
use super::{DeletionStatus, User};
use ekdys_core::encoding::{append_hex, parse_user_id};
use ekdys_peer::account::management::{USER_PAGE_SIZE, UserPage};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::ops::Bound::{Excluded, Unbounded};

type Id = [u8; 16];

enum State {
    Account(bool),
    Deletion(DeletionStatus),
}

fn write_id(text: &mut String, id: &Id) {
    text.clear();
    text.push_str("user:");
    append_hex(text, id);
}

pub(super) fn list(
    users: &[User],
    deletions: &BTreeMap<Id, DeletionStatus>,
    page: &UserPage,
    check: &dyn Fn() -> Result<(), &'static str>,
) -> Result<Value, &'static str> {
    // IDs are nonzero. The cursor itself is excluded from both sources.
    let after = page
        .after
        .as_deref()
        .and_then(parse_user_id)
        .unwrap_or_default();
    let email = page.query.as_deref().filter(|query| query.contains('@'));
    let fragment = page
        .query
        .as_deref()
        .filter(|_| email.is_none())
        .map(str::to_ascii_lowercase);
    let mut scratch = String::new();
    let mut matches_id = |id: &Id| {
        fragment.as_ref().is_none_or(|query| {
            write_id(&mut scratch, id);
            scratch.contains(query)
        })
    };

    // The history is ordered and contains no email addresses. Stop as soon
    // as we have the page and a single lookahead row for the next cursor.
    let mut rows = Vec::with_capacity(USER_PAGE_SIZE + 1);
    if email.is_none() {
        for (&id, &status) in deletions.range((Excluded(after), Unbounded)) {
            check()?;
            if matches_id(&id) {
                rows.push((id, State::Deletion(status)));
                if rows.len() > USER_PAGE_SIZE {
                    break;
                }
            }
        }
    }
    // Active accounts are in registration order. Keep only the earliest
    // candidates and discard the previous tail before inserting a new row.
    for user in users {
        check()?;
        let id = user.id;
        if id <= after || (rows.len() > USER_PAGE_SIZE && id > rows[USER_PAGE_SIZE].0) {
            continue;
        }
        if email.is_some_and(|address| !user.email.eq_ignore_ascii_case(address))
            || !matches_id(&id)
        {
            continue;
        }
        if rows.len() > USER_PAGE_SIZE {
            rows.pop();
        }
        let index = rows.partition_point(|(current, _)| *current < id);
        rows.insert(index, (id, State::Account(user.enabled)));
    }

    let more = rows.len() > USER_PAGE_SIZE;
    let users: Vec<_> = rows
        .into_iter()
        .take(USER_PAGE_SIZE)
        .map(|(id, state)| {
            let mut text = String::with_capacity("user:".len() + id.len() * 2);
            write_id(&mut text, &id);
            match state {
                State::Account(enabled) => json!({"id":text, "enabled":enabled}),
                State::Deletion(status) => json!({"id":text, "status":status.label()}),
            }
        })
        .collect();
    let next = more.then(|| &users[USER_PAGE_SIZE - 1]["id"]);
    Ok(json!({"state":"listed", "next":next, "users":users}))
}

#[cfg(test)]
mod tests;
