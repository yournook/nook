//! The rest is tested with a repository in `follow/tests/bring_in_base.rs`.

use std::time::SystemTime;

use nook_protocol::hold::Hold;
use nook_protocol::stop::{Stop, StoppedBy};

use super::{Passing, passing};
use crate::Error;
use crate::records::task::TaskId;

/// `docs/task-model.md#a-pull-request-that-has-to-be-up-to-date`
#[test]
fn what_passes_by_itself_is_not_recorded() {
    let id = TaskId::new(1).unwrap();
    let text = || "x".to_owned();
    let of_this_task = [
        Error::HeldBack { hold: Hold::Memory },
        Error::RunNotOver { id },
        Error::WorktreeChanged { text: text() },
    ];
    for error in of_this_task {
        assert!(
            matches!(passing(&error), Some(Passing::ThisTask)),
            "{error}"
        );
    }
    let (what, detail) = (text(), "API rate limit exceeded".to_owned());
    let stop = Stop {
        by: StoppedBy::User,
        reason: None,
        at: SystemTime::UNIX_EPOCH,
    };
    let of_all = [
        Error::DaemonStopping,
        Error::ProjectStopped { stop },
        Error::NoAnswer {
            what,
            detail: text(),
        },
        Error::GitHub { detail },
    ];
    for error in of_all {
        assert!(
            matches!(passing(&error), Some(Passing::EveryTask)),
            "{error}"
        );
    }
    assert!(passing(&Error::other("it conflicts in code")).is_none());
}
