//! `nook task rerun-ci`: running the checks of a pull request on GitHub again.

use std::fmt::Write as _;

use clap::Args;
use nook_client as client;
use nook_client::text::one_line;
use nook_core::protocol::{Request, Response};
use nook_core::pull_request::RerunAnswer;
use nook_core::task::TaskId;

use crate::{Here, terminal};

/// Run the checks of the pull request of a task again that failed or were cut off.
///
/// They run on GitHub, on the same commit. The agent does not run, and nothing is
/// pushed. `nook task recheck` runs the gates on this machine instead.
///
/// A check that was cut off has no result: its machine was stopped or never came.
/// That does not say why. If the same check is cut off again, the code may be the
/// reason, and `nook task fix` lets the agent look for it.
///
/// Nook never does this on its own, because running checks until they pass would hide
/// a flaky test. `nook status` shows each time that you did it, with the checks and
/// how they had ended.
///
/// GitHub is asked for the jobs that did not succeed, and also runs those that need
/// them. It is refused, and nothing changes, if a run has not ended yet, if the pull
/// request has another commit than the task, if no check of GitHub Actions failed or
/// was cut off, or if GitHub refuses, for example because the run is too old or your
/// login may not do it.
///
/// Returns at once. The task then waits for the checks as after a push. It needs the
/// GitHub CLI, `gh`, with a login.
#[derive(Debug, Args)]
pub struct RerunCiArgs {
    /// The ID of the task.
    task_id: TaskId,
}

/// Has GitHub run the checks of the task again, and says which.
pub fn rerun_ci(here: &mut Here, args: &RerunCiArgs) -> anyhow::Result<()> {
    let request = Request::RerunCi {
        project: here.name(),
        task: args.task_id,
    };
    match here.connection.request(&request)? {
        Response::ChecksRunAgain(answer) => terminal::print(&summary(args.task_id, &answer)),
        other => Err(client::unexpected(other)),
    }
}

fn summary(id: TaskId, answer: &RerunAnswer) -> String {
    let names = |names: &[String]| one_line(&names.join(", "));
    let mut text = format!(
        "GitHub runs again for task {id}: {}\n",
        names(&answer.checks)
    );
    if let Some(why) = &answer.refused {
        let _ = writeln!(text, "GitHub refused the others: {}", one_line(why));
    }
    if !answer.elsewhere.is_empty() {
        let names = names(&answer.elsewhere);
        let _ = writeln!(text, "only their own app can run these again: {names}");
    }
    if !answer.unknown.is_empty() {
        let names = names(&answer.unknown);
        let _ = writeln!(text, "Nook does not know whether these run again: {names}");
    }
    text
}

#[cfg(test)]
mod tests {
    use nook_core::pull_request::RerunAnswer;
    use nook_core::task::TaskId;

    use super::summary;

    #[test]
    fn the_checks_that_do_not_run_again_are_named_too() {
        let id = TaskId::new(3).unwrap();
        let mut answer = RerunAnswer {
            checks: vec!["test".to_owned(), "lint\u{1b}".to_owned()],
            elsewhere: Vec::new(),
            unknown: Vec::new(),
            refused: None,
        };
        let first = "GitHub runs again for task 3: test, lint\\u{1b}\n";
        assert_eq!(summary(id, &answer), first);

        answer.elsewhere.push("coverage".to_owned());
        answer.unknown.push("Test Results".to_owned());
        answer.refused = Some("too old".to_owned());
        let rest = "GitHub refused the others: too old\n\
                    only their own app can run these again: coverage\n\
                    Nook does not know whether these run again: Test Results\n";
        assert_eq!(summary(id, &answer), format!("{first}{rest}"));
    }
}
