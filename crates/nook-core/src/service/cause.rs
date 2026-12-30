//! What `nook-protocol` says about why a task needs a person, with what only the daemon can
//! add: where to look, from the runs of the task, and the [`Action`]s that help.

use nook_protocol::event::CheckOutcome;

pub(crate) use self::action::{Accepted, InTheWay};
use crate::records::status::TaskDetails;
use crate::records::task::Task;
use crate::run::fix;

pub use nook_protocol::cause::*;

pub mod action;
pub mod place;

/// Why `task` needs a person and what helps, or `None` if it needs nobody. `accepted` says what the
/// rules allow now, and `details` are of the same moment, with whether the task can be resumed.
pub(crate) fn needs_you(
    task: &Task,
    accepted: &Accepted,
    details: &TaskDetails,
) -> Option<NeedsYou> {
    let mut causes = task.causes();
    for cause in &mut causes {
        let kind = match cause.kind {
            CauseKind::Review => CauseKind::of_signals(&details.signals),
            CauseKind::GateFailed if only_ran_out_of_time(details) => CauseKind::GateTimedOut,
            kind => kind,
        };
        cause.kind = kind;
        kind.text().clone_into(&mut cause.text);
        cause.look_at = place::of(kind, details, &accepted.runs);
    }
    let kinds: Vec<_> = causes.iter().map(|cause| cause.kind).collect();
    (!causes.is_empty()).then(|| NeedsYou {
        actions: action::for_causes(&kinds, task, accepted, details),
        causes,
    })
}

/// Whether more time can be enough for each gate that did not pass.
fn only_ran_out_of_time(details: &TaskDetails) -> bool {
    let mut outcomes = fix::failed_gates(details).map(|gate| gate.result.outcome);
    let first = outcomes.next();
    first == Some(CheckOutcome::TimedOut) && outcomes.all(|it| it == CheckOutcome::TimedOut)
}

#[cfg(test)]
mod tests;
