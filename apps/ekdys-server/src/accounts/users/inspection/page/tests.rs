use super::*;
use std::cell::Cell;
use zeroize::Zeroizing;

fn account(n: u128) -> User {
    User {
        id: n.to_be_bytes(),
        email: Zeroizing::new(format!("A{n}@example.test")),
        enabled: n.is_multiple_of(2),
        material: Zeroizing::new([0; 64]),
        device_generation: 0,
        devices: vec![],
    }
}

fn id(n: u128) -> String {
    format!("user:{n:032x}")
}

#[test]
fn pages_merge_unsorted_accounts_with_history_without_repeating_the_cursor() {
    let count = USER_PAGE_SIZE as u128 * 3;
    let accounts: Vec<_> = (1..=count)
        .rev()
        .filter(|n| n % 3 != 0)
        .map(account)
        .collect();
    let history = (3..=count)
        .step_by(3)
        .map(|n| (n.to_be_bytes(), DeletionStatus::Deleted))
        .collect();
    let mut page = UserPage {
        after: None,
        query: None,
    };
    for start in (1..=count).step_by(USER_PAGE_SIZE) {
        let result = list(&accounts, &history, &page, &|| Ok(())).unwrap();
        let expected: Vec<_> = (start..start + USER_PAGE_SIZE as u128)
            .map(|n| {
                if n % 3 == 0 {
                    json!({"id":id(n), "status":"deleted"})
                } else {
                    json!({"id":id(n), "enabled":n % 2 == 0})
                }
            })
            .collect();
        assert_eq!(result["users"], json!(expected));
        let last = start + USER_PAGE_SIZE as u128 - 1;
        page.after = (last < count).then(|| id(last));
        assert_eq!(result["next"], json!(page.after));
    }
}

#[test]
fn only_the_next_history_window_is_visited_and_cancellation_propagates() {
    let history: BTreeMap<_, _> = (1_u128..=4096)
        .map(|n| (n.to_be_bytes(), DeletionStatus::Pending))
        .collect();
    let mut page = UserPage {
        after: Some(id(4000)),
        query: None,
    };
    let visited = Cell::new(0);
    let result = list(&[], &history, &page, &|| {
        visited.set(visited.get() + 1);
        Ok(())
    })
    .unwrap();
    assert_eq!(visited.get(), USER_PAGE_SIZE + 1);
    assert_eq!(
        result["users"][0],
        json!({"id": id(4001), "status":"deletion_pending"})
    );
    page.query = Some("no-match".into());
    assert_eq!(
        list(&[], &history, &page, &|| Err("cancelled")),
        Err("cancelled")
    );
    page.after = Some(id(4096));
    assert_eq!(
        list(&[], &history, &page, &|| panic!("past end")).unwrap()["users"],
        json!([])
    );
}

#[test]
fn search_distinguishes_exact_email_from_public_id_fragments() {
    let history = BTreeMap::from([(0xabc_u128.to_be_bytes(), DeletionStatus::Pending)]);
    let accounts = [account(0xab), account(17)];
    let search = |query: &str| {
        let page = UserPage {
            query: Some(query.into()),
            after: None,
        };
        list(&accounts, &history, &page, &|| Ok(())).unwrap()
    };
    assert_eq!(
        search("AB")["users"],
        json!([
            {"id":id(0xab), "enabled":false},
            {"id":id(0xabc), "status":"deletion_pending"}
        ])
    );
    assert_eq!(search("UsEr:0")["users"].as_array().unwrap().len(), 3);
    assert_eq!(
        search("a17@EXAMPLE.test")["users"],
        json!([{"id":id(17),"enabled":false}])
    );
    assert_eq!(search("@example.test")["users"], json!([]));
    assert_eq!(search("171")["users"], json!([]));
}
