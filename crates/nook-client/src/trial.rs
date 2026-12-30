//! What the clients say about a trial of the gates of a project.

use nook_protocol::event::LeftProcess;
use nook_protocol::protocol::EndedStep;

use crate::text::{lines, one_line};

/// What the user has to know before they agree to a trial on `machine`.
#[must_use]
pub fn runs_commands(machine: &str) -> String {
    format!(
        "Nook can try the setup and the gates now, on the present commit, and then the teardown \
         if there is one. This runs these commands of the project on {machine}, in a worktree \
         that is removed afterwards."
    )
}

/// How a step ended, and the end of its output if it did not pass.
#[must_use]
pub fn result(ended: &EndedStep) -> (String, String) {
    let step = one_line(&ended.step.to_string());
    let seconds = ended.duration.as_secs_f64();
    match &ended.failure {
        None => (format!("{step} passed ({seconds:.1}s)"), String::new()),
        Some(failure) => {
            let reason = one_line(&failure.reason);
            let result = format!("{step} did not pass: {reason} ({seconds:.1}s)");
            (result, lines(&failure.output))
        }
    }
}

/// Says that `process` outlives the trial.
#[must_use]
pub fn still_runs(process: &LeftProcess) -> String {
    format!(
        "still runs, because it left its process group: {} {}",
        process.pid,
        one_line(&process.command)
    )
}

/// What a trial that is over means for the user.
#[must_use]
pub fn conclusion(is_stopped: bool, has_failed: bool) -> &'static str {
    match (is_stopped, has_failed) {
        (true, _) => "The trial was stopped. Its worktree is gone.",
        (false, false) => "Everything passed. The worktree of the trial is gone.",
        (false, true) => {
            "What does not pass now fails in every task, whatever the agent does. Correct the \
             code, or take the command out of nook.toml. Then try again with `nook init --try`."
        }
    }
}
