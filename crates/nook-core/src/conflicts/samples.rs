use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{
    About, Comes, Conflict, ConflictWith, FoundConflicts, LookedTask, NotKnown, OtherTask,
    TaskConflicts,
};
use crate::taken_in::Turned;
use crate::task::{TaskId, TaskState};

fn looked_at() -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(1_700_000_000_123)
}

pub(crate) fn sample_found() -> FoundConflicts {
    let id = |id| TaskId::new(id).unwrap();
    let not_known = [
        About::Project,
        About::Task(id(7)),
        About::Base(id(7)),
        About::Tasks(id(7), id(8)),
    ];
    FoundConflicts {
        looked_at: Some(looked_at()),
        base: "main".to_owned(),
        tasks: vec![
            LookedTask {
                task: id(7),
                commit: Some("c0ffee".to_owned()),
            },
            LookedTask {
                task: id(8),
                commit: None,
            },
        ],
        conflicts: vec![
            Conflict {
                task: id(7),
                with: None,
                files: vec!["src/lib.rs".to_owned()],
                more_files: 0,
            },
            Conflict {
                task: id(7),
                with: Some(id(8)),
                files: vec!["src/lib.rs".to_owned()],
                more_files: 3,
            },
        ],
        not_known: not_known
            .map(|about| NotKnown {
                about,
                why: "it took too long".to_owned(),
            })
            .to_vec(),
    }
}

pub(crate) fn sample_conflicts() -> TaskConflicts {
    let with = |comes| ConflictWith {
        base: "main".to_owned(),
        task: None,
        files: vec!["src/lib.rs".to_owned()],
        more_files: 0,
        comes,
        turned: None,
    };
    let other = ConflictWith {
        base: "main".to_owned(),
        task: Some(OtherTask {
            id: TaskId::new(8).unwrap(),
            title: "Add \"it\"".to_owned(),
            state: TaskState::Verifying,
            pull_request: Some(40),
            merges_by_itself: true,
        }),
        files: vec!["src/lib.rs".to_owned()],
        more_files: 3,
        comes: Comes::AfterAMerge,
        turned: None,
    };
    TaskConflicts {
        looked_at: Some(looked_at()),
        not_known: Some("it took too long".to_owned()),
        with: vec![
            with(Comes::AfterTheAgent),
            with(Comes::AfterAnotherRun),
            with(Comes::Now),
            with(Comes::BeingSolved),
            other.clone(),
            ConflictWith {
                comes: Comes::TakenIn,
                turned: Some(Turned::AutoMergeOff),
                ..other
            },
        ],
    }
}
