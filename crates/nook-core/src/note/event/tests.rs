use crate::event::{Decider, Decision, StateChanged, Verdict};
use crate::store::EventStore;
use crate::store::fixture::{Fixture, change, created, note};
use crate::task::TaskState;

#[test]
fn the_last_note_of_a_task_is_kept_until_a_person_decides() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    store.create_task(|_| created("nook/2")).unwrap();
    let data = |store: &EventStore| {
        let sql = "SELECT data FROM events WHERE kind = 'note_left'";
        let data: String = store.conn().query_row(sql, [], |row| row.get(0)).unwrap();
        serde_json::from_str::<serde_json::Value>(&data).unwrap()
    };

    store.record_note(id, note("first\nmore")).unwrap();
    assert_eq!(
        data(&store),
        serde_json::json!({
            "text": "first\nmore", "is_cut": false, "is_complete": true,
            "before_sent_back": false,
        })
    );
    store.record_note(id, note("second")).unwrap();
    let failed = change(TaskState::Preparing, TaskState::NeedsReview, "look");
    let task = store.change_state(id, failed).unwrap();
    assert_eq!(task.note.as_deref(), Some("second"));
    let tasks = store.tasks().unwrap();
    assert_eq!(tasks[1].note, None);
    assert_eq!(fixture.open().tasks().unwrap(), tasks);

    let approved = StateChanged {
        decision: Some(Decision {
            by: Decider::User,
            commit: "c0ffee".to_owned(),
            verdict: Verdict::Approved { reason: None },
        }),
        ..change(TaskState::NeedsReview, TaskState::Passed, "read")
    };
    assert_eq!(store.change_state(id, approved).unwrap().note, None);
    assert_eq!(fixture.open().task(id).unwrap().note, None);
}
