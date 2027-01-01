//! Why a task needs a person, with what only the daemon can add: where to look, and the [`Action`]s
//! that help.

use nook_protocol::event::CheckOutcome;

pub(crate) use self::action::{Accepted, InTheWay};
use crate::records::status::TaskDetails;
use crate::records::task::Task;
use crate::run::fix;

pub use nook_protocol::cause::*;

pub mod action;
pub mod place;

/// `None` if the task needs nobody. `accepted` and `details` are of the same moment.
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

fn only_ran_out_of_time(details: &TaskDetails) -> bool {
    let mut outcomes = fix::failed_gates(details).map(|gate| gate.result.outcome);
    let first = outcomes.next();
    first == Some(CheckOutcome::TimedOut) && outcomes.all(|it| it == CheckOutcome::TimedOut)
}

#[cfg(test)]
mod tests;
