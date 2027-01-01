use nook_protocol::decision::event::{Decider, Decision, Verdict};
use nook_protocol::event::StateChanged;

use crate::records::store::fixture::{Fixture, change, created};
use crate::records::task::TaskState;

#[test]
fn a_decision_is_stored_with_stable_names() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    let decided = |from, to, verdict| StateChanged {
        decision: Some(Decision {
            by: Decider::User,
            commit: "c0ffee".to_owned(),
            verdict,
        }),
        ..change(from, to, "decided")
    };
    let approved = Verdict::Approved { reason: None };
    let change_approved = decided(TaskState::Preparing, TaskState::Passed, approved);
    store.change_state(id, change_approved).unwrap();
    let rejected = Verdict::Rejected {
        reason: "no".to_owned(),
    };
    let change_rejected = decided(TaskState::Passed, TaskState::Failed, rejected);
    store.change_state(id, change_rejected).unwrap();

    let rows: Vec<(String, String)> = store
        .conn()
        .prepare("SELECT kind, data FROM events WHERE seq > 1 ORDER BY seq")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let data =
        |index: usize| -> serde_json::Value { serde_json::from_str(&rows[index].1).unwrap() };
    assert!(rows.iter().all(|row| row.0 == "state_changed"));
    assert_eq!(
        data(0),
        serde_json::json!({
            "from": "preparing",
            "to": "passed",
            "reason": "decided",
            "decision": {
                "by": "user",
                "commit": "c0ffee",
                "verdict": "approved",
                "reason": null,
            },
        })
    );
    assert_eq!(
        data(1)["decision"],
        serde_json::json!({
            "by": "user",
            "commit": "c0ffee",
            "verdict": "rejected",
            "reason": "no",
        })
    );
}
