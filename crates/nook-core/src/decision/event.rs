//! What is recorded about a decision of a person.

use serde::{Deserialize, Serialize};

/// A decision of a person about a task that needs review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    /// Who decided.
    pub by: Decider,
    /// The commit of the task that was decided about: the last one recorded,
    /// which the checks ran against.
    pub commit: String,
    /// What was decided, and why.
    #[serde(flatten)]
    pub verdict: Verdict,
}

/// Who made a [`Decision`], as opposed to a check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decider {
    /// The person who runs nook.
    User,
}

/// What a person decided.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum Verdict {
    /// The task passes, with a reason if the person gave one.
    Approved { reason: Option<String> },
    /// The task fails, for a reason that was required.
    Rejected { reason: String },
}

#[cfg(test)]
mod tests {
    use super::{Decider, Decision, Verdict};
    use crate::event::{Event, StateChanged};
    use crate::store::fixture::{Fixture, change, created};
    use crate::task::TaskState;

    #[test]
    fn a_decision_is_stored_with_stable_names_and_older_changes_have_none() {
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
        let old = r#"{"from":"failed","to":"cleaned","reason":"old"}"#;
        store
            .conn()
            .execute(
                "INSERT INTO events (task_id, kind, data, recorded_at)
                 VALUES (?1, 'state_changed', ?2, 0)",
                rusqlite::params![id, old],
            )
            .unwrap();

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
        let events = store.events(id).unwrap();
        let Some(Event::StateChanged(last)) = events.last().map(|recorded| &recorded.event) else {
            panic!("the last event is not a state change: {events:?}");
        };
        assert_eq!(last.decision, None);
    }
}
