//! The commands that a text of Nook names, for a user who works with another machine.
//!
//! The daemon does not know from where it is asked, so it says `nook task drop 3`. Whoever
//! pastes that on their own machine would drop the task there that has the same number. The
//! same goes for the settings in `~/.nook/nook.toml`, which each machine has.

use nook_core::config::IS_PERSONAL;
use nook_core::event::{Event, NOTHING_CHECKED, SignalKind};
use nook_core::issue::known::IssueSync;
use nook_core::protocol::Response;
use nook_core::status::TaskReport;
use nook_core::task::TaskState;

use crate::ssh::Host;

/// What `nook --host` refuses, because it is about the machine on which it runs.
const ONLY_THERE: [&str; 5] = ["daemon", "hook", "init", "project relocate", "self"];

/// The settings of the user for every project.
const SETTINGS: &str = "~/.nook/nook.toml";

impl Host {
    /// How the user calls nook with `arguments` for the daemon there.
    #[must_use]
    pub fn command(&self, arguments: &str) -> String {
        format!("nook --host {self} {arguments}")
    }

    /// `text`, which Nook wrote, with each command in backticks as the user calls it for the
    /// daemon there. One that has to run there is said to be on that machine, and so are a
    /// command of `gh`, whose login each machine has for itself, and the settings of the user,
    /// unless it is one that [the program here reads](IS_PERSONAL).
    #[must_use]
    pub fn commands_in(&self, text: &str) -> String {
        let mut parts = text.split("`nook ");
        let before = parts.next().unwrap_or_default().to_owned();
        let named = parts.map(|part| {
            let is_only_there = ONLY_THERE.iter().any(|command| part.starts_with(command));
            match part.split_once('`') {
                Some((arguments, rest)) if is_only_there => {
                    format!("`nook {arguments}` on {self}{rest}")
                }
                _ => format!("`{}", self.command(part)),
            }
        });
        let text = before + &named.collect::<String>();
        let mut parts = text.split("`gh ");
        let before = parts.next().unwrap_or_default().to_owned();
        let named = parts.map(|part| match part.split_once('`') {
            Some((arguments, rest)) => format!("`gh {arguments}` on {self}{rest}"),
            None => format!("`gh {part}"),
        });
        let text = before + &named.collect::<String>();
        let settings = format!("{SETTINGS} on {self}");
        let parts = text.split(IS_PERSONAL);
        let named: Vec<_> = parts
            .map(|part| part.replace(SETTINGS, &settings))
            .collect();
        named.join(IS_PERSONAL)
    }

    /// `response` of the daemon there, with the commands in what Nook wrote as
    /// [`Self::commands_in`] gives them. What a person or an agent wrote stays.
    pub(crate) fn commands_of(&self, mut response: Response) -> Response {
        for text in texts_of(&mut response) {
            *text = self.commands_in(text);
        }
        for (state, reason) in reasons_of(&mut response) {
            *reason = self.reason_in(state, reason);
        }
        response
    }

    /// Why a task is in `state`. Nook wrote all of it only if the state is Error, because of an
    /// error of its own or of the settings. In any other, a person or an agent can have written
    /// a part, so only the sentence about the missing gate is for the machine there.
    fn reason_in(&self, state: TaskState, reason: &str) -> String {
        if state == TaskState::Error {
            return self.commands_in(reason);
        }
        reason.replace(NOTHING_CHECKED, &self.commands_in(NOTHING_CHECKED))
    }
}

/// The texts of `response` that Nook wrote and that can name a command. Why a pull request is
/// too early is none of them: it goes back to the daemon with the rest of the plan, which has
/// to be the same there. So whoever shows it calls [`Host::commands_in`].
fn texts_of(response: &mut Response) -> Vec<&mut String> {
    match response {
        Response::Error { message, .. } => vec![message],
        Response::Snapshot(snapshot) => {
            let tasks = snapshot.tasks.iter_mut();
            let texts = tasks.flat_map(|task| {
                let failed = task.push_failed.as_mut().map(|it| &mut it.detail);
                let unreachable = task.pull_request_unreachable.as_mut();
                let unreachable = unreachable.map(|it| &mut it.detail);
                failed.into_iter().chain(unreachable)
            });
            texts.collect()
        }
        Response::Event(recorded) => match &mut recorded.event {
            Event::PushFailed(failed) => vec![&mut failed.detail],
            Event::PullRequestUnreachable(unreachable) => vec![&mut unreachable.detail],
            _ => Vec::new(),
        },
        Response::TaskDetails(details) => {
            let failed = details.push_failed.as_mut().map(|it| &mut it.detail);
            let unreachable = details.pull_request_unreachable.as_mut();
            let unreachable = unreachable.map(|it| &mut it.detail);
            // The detail of another signal can quote what an agent wrote.
            let signals = details.signals.iter_mut();
            let no_gate = signals.filter(|signal| signal.kind == SignalKind::NoGate);
            let texts = failed.into_iter().chain(unreachable);
            let texts = texts.chain(details.cannot_resume.as_mut());
            texts.chain(no_gate.map(|it| &mut it.detail)).collect()
        }
        Response::TasksRefused { mistakes } | Response::FileRefused { mistakes } => {
            mistakes.iter_mut().map(|it| &mut it.message).collect()
        }
        Response::ProjectAdded(added) => added.kind_hints.iter_mut().collect(),
        Response::Tasks { issues, hints, .. } => {
            let about_issues = issues.iter_mut().flat_map(|issues| texts_about(issues));
            about_issues.chain(hints).collect()
        }
        Response::IssueSync { issues } => issues.iter_mut().flat_map(texts_about).collect(),
        Response::IssuesSynced { issues, .. } => texts_about(issues).collect(),
        _ => Vec::new(),
    }
}

/// Why each task of `response` is in its state.
fn reasons_of(response: &mut Response) -> Vec<(TaskState, &mut String)> {
    fn of(task: &mut TaskReport) -> (TaskState, &mut String) {
        (task.state, &mut task.reason)
    }
    match response {
        Response::Snapshot(snapshot) => {
            let tasks = snapshot.tasks.iter_mut();
            tasks.map(|task| (task.state, &mut task.reason)).collect()
        }
        Response::Event(recorded) => match &mut recorded.event {
            Event::StateChanged(change) => vec![(change.to, &mut change.reason)],
            _ => Vec::new(),
        },
        Response::TaskDetails(details) => vec![of(&mut details.task)],
        Response::Task(task) => vec![of(task)],
        Response::TasksRequested { tasks } => tasks.iter_mut().map(|it| of(&mut it.task)).collect(),
        Response::FileApplied { created, changed } => {
            let tasks = created.iter_mut().chain(changed);
            tasks.map(|it| of(&mut it.task)).collect()
        }
        Response::Tasks { tasks, .. }
        | Response::IssuesSynced { tasks, .. }
        | Response::BehindChanged { tasks } => tasks.iter_mut().map(of).collect(),
        _ => Vec::new(),
    }
}

fn texts_about(issues: &mut IssueSync) -> impl Iterator<Item = &mut String> {
    let reasons = issues.left_out.iter_mut().map(|issue| &mut issue.reason);
    reasons
        .chain(&mut issues.problem)
        .chain(&mut issues.no_tasks)
}

#[cfg(test)]
mod tests;
