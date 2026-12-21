//! What is recorded about the note of an agent.

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::Event;
use crate::store::EventStore;
#[cfg(doc)]
use crate::store::StoreError;
use crate::subscription::TaskOverview;
#[cfg(doc)]
use crate::task::TaskError;
use crate::task::TaskId;

/// The data of [`Event::NoteLeft`]: what the agent wants somebody to know. The agent
/// wrote it, so it can be wrong.
///
/// The agent left the note for the user in its last message. Recorded once for a run, after
/// the agent has ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentNote {
    /// The text, which is never blank and has no control characters other than line
    /// breaks.
    pub text: String,
    /// Whether the note was too long and only its beginning is here.
    pub is_cut: bool,
    /// Whether the note had its beginning and its end. Without one of them, `text` can
    /// have more of the last message than what was meant as the note.
    pub is_complete: bool,
}

impl AgentNote {
    /// Changes the overview of the task, if there is one.
    pub(crate) fn apply_to(&self, overview: Option<&mut TaskOverview>) {
        if let Some(overview) = overview {
            overview.note = Some(self.first_line());
        }
    }

    /// Changes the row of the task `id`.
    pub(crate) fn apply_to_table(&self, conn: &Connection, id: TaskId) -> rusqlite::Result<()> {
        conn.execute(
            "UPDATE tasks SET note = ?2 WHERE id = ?1",
            params![id, self.first_line()],
        )?;
        Ok(())
    }
}

impl EventStore {
    /// Records the note that the agent of a task left.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub(crate) fn record_note(&mut self, id: TaskId, note: AgentNote) -> Result<(), Error> {
        self.record(id, &Event::NoteLeft(note))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::AgentNote;
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn sample_note() -> AgentNote {
        AgentNote {
            text: "the docs\nare wrong".to_owned(),
            is_cut: false,
            is_complete: true,
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        vec![sample_recorded(15, Event::NoteLeft(sample_note()))]
    }
}

#[cfg(test)]
mod tests {
    use crate::event::{Decider, Decision, StateChanged, Verdict};
    use crate::store::EventStore;
    use crate::store::fixture::{Fixture, change, created, note};
    use crate::task::TaskState;

    #[test]
    fn the_last_note_of_a_task_is_kept_until_a_person_decides_and_is_rebuilt() {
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
            serde_json::json!({ "text": "first\nmore", "is_cut": false, "is_complete": true })
        );
        store.record_note(id, note("second")).unwrap();
        let failed = change(TaskState::Preparing, TaskState::NeedsReview, "look");
        let task = store.change_state(id, failed).unwrap();
        assert_eq!(task.note.as_deref(), Some("second"));
        let tasks = store.tasks().unwrap();
        assert_eq!(tasks[1].note, None);
        store.rebuild().unwrap();
        assert_eq!(store.tasks().unwrap(), tasks);

        let approved = StateChanged {
            decision: Some(Decision {
                by: Decider::User,
                commit: "c0ffee".to_owned(),
                verdict: Verdict::Approved { reason: None },
            }),
            ..change(TaskState::NeedsReview, TaskState::Passed, "read")
        };
        assert_eq!(store.change_state(id, approved).unwrap().note, None);
        store.rebuild().unwrap();
        assert_eq!(store.task(id).unwrap().note, None);
    }
}
