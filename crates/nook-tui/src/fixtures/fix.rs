//! What would be fixed of a task.

use nook_core::fix::{Fault, FaultReport, FixPlan};
use nook_core::pull_request::Problem;
use nook_core::task::TaskState;

use crate::app::App;

/// What would be fixed of the chosen task, as the daemon finds it.
pub(crate) fn fix_plan(app: &App) -> FixPlan {
    let overview = app
        .current()
        .and_then(|id| app.spaces.shown().live.task(id));
    let overview = overview.expect("a task is chosen");
    let report = |fault: Fault, details: &[&str]| FaultReport {
        fault,
        details: details.iter().map(|&line| line.to_owned()).collect(),
    };
    let said = ["mika: The limit has to stay configurable."];
    let mut faults = Vec::new();
    if overview.state == TaskState::Failed {
        let gate = Fault::GateNotPassed {
            name: "test".to_owned(),
        };
        faults.push(report(gate, &["test export::quotes_a_comma ... FAILED"]));
    }
    for problem in overview.pull_request_problems() {
        faults.push(match problem {
            Problem::Closed => report(Fault::Closed, &said),
            Problem::Conflict(base) => {
                let base = base.to_string();
                report(Fault::Conflict { base }, &["src/mailer.rs"])
            }
            Problem::ChangesRequested(by) => {
                let by = by.into_iter().map(str::to_owned).collect();
                report(Fault::ChangesRequested { by }, &said)
            }
            Problem::ChecksFailed(names) => {
                let name = names.join(", ");
                let line = "test login_locks_after_5_attempts ... FAILED";
                report(Fault::CheckFailed { name }, &[line])
            }
            Problem::ChecksCutOff(names, times) => {
                let name = names.join(", ");
                report(Fault::CheckCutOff { name, times }, &[])
            }
            Problem::Merged => continue,
        });
    }
    let task = overview.id;
    FixPlan {
        pull_request: overview.pull_request.as_ref().map(|open| open.number),
        prompt: format!("Fix what is wrong with task {task}.\n\n## What the user asked for\n"),
        ignored_comments: 0,
        as_of: 30,
        faults,
    }
}
