//! Another branch or tag, or a shared Git setting, changed while the task ran.
//!
//! Nook cannot tell whether the agent or a person changed it. A branch that moved
//! in another worktree is not here, see [`refs`](crate::refs). A setting is here
//! only if it changed in an earlier run, because the run itself ends in an Error.

use super::Facts;
use crate::event::{Signal, SignalKind, Subject};

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    let mut signals: Vec<Signal> = facts
        .ref_changes
        .iter()
        .map(|change| Signal {
            kind: SignalKind::RefChanged,
            subject: Some(Subject::Ref {
                name: change.name.clone(),
                old: change.old.clone(),
                new: change.new.clone(),
            }),
            detail: format!("{change} while the task ran"),
        })
        .collect();
    // The refs are compared twice in a run, and again in every later one.
    signals.sort();
    signals.dedup();
    signals
}
