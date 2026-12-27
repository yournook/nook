//! Running the checks of a pull request on GitHub again: what the dialog says, what is said
//! after it, and what the details say about checks without a result.

use nook_client::text::one_line;
use nook_core::pull_request::{CiRerun, PullRequestStatus, RerunAnswer, cut_off};
use nook_core::task::Task;

use crate::action::Action;
use crate::app::{App, Bottom};
use crate::form::{Form, Purpose};

/// The checks that would run again, with those that ended in the same way in one line, and
/// what that means.
pub(crate) fn says(overview: &Task) -> Vec<String> {
    let checks = overview.checks_to_run_again().unwrap_or_default();
    let mut times: Vec<usize> = checks.iter().map(|check| check.times_cut_off()).collect();
    times.sort_unstable_by(|one, other| other.cmp(one));
    times.dedup();
    let mut lines: Vec<String> = Vec::new();
    for times in times {
        let how = match times {
            0 => "failed".to_owned(),
            times => cut_off(times),
        };
        let names = checks.iter().filter(|check| check.times_cut_off() == times);
        let names: Vec<&str> = names.map(|check| check.name.as_str()).collect();
        lines.push(one_line(&format!("{how}: {}", names.join(", "))));
    }
    lines.push(String::new());
    lines.push("GitHub runs them again on the same commit.".to_owned());
    lines.push("The agent does not run, and nothing is pushed.".to_owned());
    if Action::Recheck.is_possible(overview) {
        lines.push("g runs the gates on this machine again instead.".to_owned());
    }
    lines
}

/// What is said once GitHub runs checks again, for the task of `purpose`.
pub(crate) fn said(purpose: Purpose, answer: &RerunAnswer) -> Bottom {
    let task = purpose.task();
    let of_task = task.map_or_default(|task| format!(" for task {task}"));
    let mut text = format!("GitHub runs again{of_task}: {}.", answer.checks.join(", "));
    if !answer.elsewhere.is_empty() {
        let names = answer.elsewhere.join(", ");
        text = format!("{text} Only their own app can run these again: {names}.");
    }
    if !answer.unknown.is_empty() {
        let names = answer.unknown.join(", ");
        text = format!("{text} Nook does not know whether these run again: {names}.");
    }
    match &answer.refused {
        Some(why) => Bottom::Wrong(one_line(&format!("{text} It refused the others: {why}"))),
        None => Bottom::done(one_line(&text)),
    }
}

/// What is known about how each check ended, and each time that they were run again.
pub(crate) fn about(status: &PullRequestStatus, reruns: &[CiRerun]) -> Vec<String> {
    let checks = status.shown_checks().into_iter();
    let ends = checks.filter_map(|(name, check)| {
        let end = check.about_end()?;
        Some(one_line(&format!("  {name}: {end}")))
    });
    let reruns = reruns.iter().map(|rerun| {
        let told = rerun.describe(Some(status));
        one_line(&format!("{:<18}{told}", "run again"))
    });
    ends.chain(reruns).collect()
}

/// What the state line says comes next for a task whose checks were cut off.
pub(crate) fn next(overview: &Task) -> &'static str {
    if overview.runs_ci_again_first() {
        "c runs the checks again"
    } else if overview.checks_to_run_again().is_ok() {
        "fix gives the log to the agent"
    } else {
        "O opens GitHub, to run it again"
    }
}

/// What the list of keys says about the key of `action`, which runs the checks on GitHub or
/// the gates of the task `overview` again. Its dialog leads to the gates if both are possible.
pub(crate) fn in_the_menu(action: Action, overview: &Task) -> &'static str {
    match action {
        Action::Recheck => "run the gates again",
        _ if Action::Recheck.is_possible(overview) => "run CI or gates again",
        _ => "run CI again",
    }
}

impl App {
    /// The other action whose dialog `letter` opens in the place of `form`.
    pub(crate) fn leads_to(&self, form: &Form, letter: char) -> Option<Action> {
        match letter {
            'D' if !self.given_up(form).is_empty() => Some(Action::Drop),
            'g' if self.leads_to_recheck(form) => Some(Action::Recheck),
            _ => None,
        }
    }

    /// Whether the open dialog also leads to a recheck, which has the same key.
    pub(crate) fn leads_to_recheck(&self, form: &Form) -> bool {
        let Purpose::Act(Action::RerunCi, task) = form.purpose else {
            return false;
        };
        let overview = self.spaces.shown().live.task(task);
        overview.is_some_and(|overview| Action::Recheck.is_possible(overview))
    }
}
