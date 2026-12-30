//! Events for the tests of every module that takes them in.

use std::path::PathBuf;
use std::time::UNIX_EPOCH;

use super::{AgentNote, Event, RecordedEvent, StateChanged, TaskCreated};
use crate::queue::Priority;
use crate::task::{TaskId, TaskState};

#[must_use]
pub fn created(branch: &str) -> TaskCreated {
    TaskCreated {
        branch: branch.to_owned(),
        worktree: PathBuf::from("/n/worktrees/app").join(branch.replace('/', "-")),
        state: TaskState::Preparing,
        reason: "started".to_owned(),
        prompt: None,
        agent: Some("fake".to_owned()),
        scope: Vec::new(),
        interactive: false,
        issue: None,
        title: None,
        by_label: false,
        after: Vec::new(),
        blocked_by: Vec::new(),
        priority: Priority::Normal,
        from_file: None,
    }
}

#[must_use]
pub fn change(from: TaskState, to: TaskState, reason: &str) -> StateChanged {
    StateChanged {
        from,
        to,
        reason: reason.to_owned(),
        decision: None,
        retry: None,
        interrupted: false,
        resumes: false,
        or_anew: false,
        conversation_gone: false,
        agent_in_doubt: false,
        back_from: None,
        more_time: Vec::new(),
        usage_limit: None,
        unused: None,
        failure: None,
        auto_retry: false,
        limit_step: None,
        stopped_by: None,
    }
}

/// These events of task 1 as the store returns them, numbered from 1 on.
pub fn recorded(events: impl IntoIterator<Item = Event>) -> Vec<RecordedEvent> {
    let numbered = (1..).zip(events);
    numbered
        .map(|(seq, event)| RecordedEvent {
            seq,
            task: TaskId::new(1).unwrap(),
            recorded_at: UNIX_EPOCH,
            event,
        })
        .collect()
}

#[must_use]
pub fn note(text: &str) -> AgentNote {
    AgentNote {
        text: text.to_owned(),
        is_cut: false,
        is_complete: true,
    }
}
