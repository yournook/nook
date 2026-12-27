//! What the tests of the store share with those of the features that record in it.

use std::path::PathBuf;
use std::time::UNIX_EPOCH;

use nook_test_support::TempHome;
use rusqlite::Connection;

use crate::account::Accounts;
use crate::environment::Environment;
use crate::event::{AgentNote, Event, RecordedEvent, StateChanged, TaskCreated};
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::queue::Priority;
use crate::store::EventStore;
use crate::task::{TaskId, TaskState};

pub(crate) struct Fixture {
    _temp: TempHome,
    pub(crate) nook: NookDir,
    pub(crate) project: ProjectName,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        Self {
            _temp: temp,
            nook,
            project: "app".parse().unwrap(),
        }
    }

    pub(crate) fn open(&self) -> EventStore {
        EventStore::create(&self.nook, &self.project).unwrap()
    }

    pub(crate) fn accounts(&self) -> Accounts {
        Accounts::new(self.nook.clone(), Environment::default())
    }
}

impl EventStore {
    /// The database, for a test outside of the store that looks at what is stored.
    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }
}

pub(crate) fn created(branch: &str) -> TaskCreated {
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
        reach: None,
    }
}

pub(crate) fn change(from: TaskState, to: TaskState, reason: &str) -> StateChanged {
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
        rule: None,
        limit_step: None,
        run_end: None,
    }
}

/// These events of task 1 as the store returns them, numbered from 1 on.
pub(crate) fn recorded(events: impl IntoIterator<Item = Event>) -> Vec<RecordedEvent> {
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

pub(crate) fn note(text: &str) -> AgentNote {
    AgentNote {
        text: text.to_owned(),
        is_cut: false,
        is_complete: true,
        before_sent_back: false,
    }
}
