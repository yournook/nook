//! The line at the top of an open task, in the words of the terminal UI.

use nook_client::text::{WAITS_FOR_YOU, quiet};
use nook_protocol::event::Verdict;
use nook_protocol::pull_request::Readiness;
use nook_protocol::status::TaskDetails;
use nook_protocol::task::{Task, TaskState};

use crate::card::{Mark, Now, Tone, reason, standing, with_capital};
use crate::clean::one_line;
use crate::review::Review;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub mark: Mark,
    pub tone: Tone,
    /// Such as `Undecided`.
    pub name: String,
    /// Such as `4 reasons, 3 not looked at`. It can be empty.
    pub more: String,
    /// What happens next by itself, or what the person can do. It can be empty.
    pub next: String,
}

impl Status {
    /// `left` is how many reasons of the `review` were not seen.
    #[must_use]
    pub fn of(
        task: &Task,
        read: Option<(&TaskDetails, &Review)>,
        left: usize,
        now: Now<'_>,
    ) -> Self {
        let (mark, tone) = standing(task);
        let (name, next) = name_and_next(task);
        let first = read.and_then(|(_, review)| {
            let first = review.steps.iter().find(|step| step.goes_on)?;
            Some(if first.name.is_empty() {
                first.does.clone()
            } else {
                format!("{}: {}", first.name, first.does)
            })
        });
        let next = match first.filter(|_| task.needs_person()) {
            Some(first) => first,
            None => next.to_owned(),
        };
        Self {
            mark,
            tone,
            name: name.to_owned(),
            more: more(task, read, left, now),
            next,
        }
    }
}

fn more(task: &Task, read: Option<(&TaskDetails, &Review)>, left: usize, now: Now<'_>) -> String {
    let verdict = { read.as_ref() }
        .and_then(|(details, _)| details.decision.as_ref())
        .map(|decision| &decision.verdict);
    let is_approved = task.previous_state == Some(TaskState::NeedsReview)
        // A conversation that changed nothing leaves the approval as it was.
        || matches!(verdict, Some(Verdict::Approved { .. }));
    let more = match task.state {
        TaskState::Running if task.interactive || task.waits_for_user() => {
            quiet(task.activity, now.at).unwrap_or_default()
        }
        TaskState::NeedsReview => match read.map_or(0, |(_, review)| review.reasons.len()) {
            0 => String::new(),
            total => {
                let plural = if total == 1 { "" } else { "s" };
                match left {
                    0 => format!("{total} reason{plural}, all looked at"),
                    _ => format!("{total} reason{plural}, {left} not looked at"),
                }
            }
        },
        TaskState::Passed
            if is_approved && task.pull_request.is_none() && task.push_failed.is_none() =>
        {
            match verdict {
                Some(Verdict::Approved {
                    reason: Some(reason),
                }) => format!("Approved by you: {reason}"),
                _ => "Approved by you".to_owned(),
            }
        }
        _ => reason(task, now, true),
    };
    // It can have changed after the results were read.
    let about = task.about_earlier().filter(|about| !more.contains(about));
    let new = task.by_hand.as_ref().and_then(|found| found.note());
    let new = new.filter(|new| !more.to_lowercase().contains(&new.to_lowercase()));
    let by_itself = read.map_or_default(|(details, _)| details.began_again.clone());
    let more = Some(more).filter(|more| !more.is_empty());
    let said = new.into_iter().chain(more).chain(about);
    let said: Vec<String> = said.chain(retries(task)).chain(by_itself).collect();
    with_capital(task, &one_line(&said.join(" · ")))
}

/// Only for a task that has stopped: how many retries it had, and why no more come.
fn retries(task: &Task) -> Option<String> {
    let has_stopped = matches!(task.state, TaskState::Failed | TaskState::Error);
    let report = { task.retries.report() }.filter(|_| has_stopped)?;
    let is_new = report.had == 0 && report.same_gate.is_none();
    (!is_new).then(|| format!("retries: {}", report.describe()))
}

fn name_and_next(task: &Task) -> (&'static str, &'static str) {
    let again = if task.next_start().is_some() {
        "Next: the agent, by itself"
    } else {
        ""
    };
    match task.state {
        _ if task.is_left_in_the_queue() => ("Stuck", ""),
        TaskState::Waiting if task.needs_person() => ("Stuck", ""),
        TaskState::Waiting => ("Waiting", "Next: the agent, once they are done"),
        TaskState::Queued => ("Queued", "Next: the agent"),
        TaskState::Running if task.waits_for_user() => (WAITS_FOR_YOU, ""),
        TaskState::Running if task.interactive => ("Talking with you", "Next: the gates"),
        TaskState::Preparing | TaskState::Running => ("Working", "Next: the gates"),
        TaskState::Verifying if task.waiting_check.is_some() => {
            ("The gates wait", "Next: you, if anything is found")
        }
        TaskState::Verifying => ("The gates run", "Next: you, if anything is found"),
        TaskState::NeedsReview => ("Undecided", ""),
        TaskState::Passed if task.needs_person() => ("Undecided", ""),
        TaskState::Passed => ("Ready", next_of_ready(task)),
        TaskState::Failed if task.rejection().is_some() => ("Rejected by you", again),
        TaskState::Failed => ("Failed", again),
        TaskState::Error => ("Stopped", again),
        TaskState::Cleaned => ("Cleaned", ""),
        TaskState::Dropped => ("Dropped", "Resume and retry use its branch"),
        TaskState::Merged => ("Merged", ""),
    }
}

fn next_of_ready(task: &Task) -> &'static str {
    // It was merged, and closing the task failed once.
    if task.not_closed.is_some() {
        return "Next: nook tries again to close it";
    }
    if task.about_earlier().is_some() {
        return "Next: a pull request, after the merge";
    }
    let can_push = task.commit_to_push().is_ok();
    // It has commits that nook did not push and does not merge, and nothing else is wrong.
    let has_others = matches!(
        task.pull_request_readiness(),
        Readiness::Open(open) if open.has_other_commits
    );
    match task.pull_request {
        Some(_) if can_push => "Next: a push to the pull request",
        None if can_push => "Next: a pull request",
        Some(_) if task.pull_request_to_merge().is_ok() => "Next: the merge",
        Some(_) if has_others => "Merge it on GitHub",
        Some(_) => "It cannot be merged yet",
        None => "",
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use nook_protocol::task::samples::task;
    use nook_protocol::task::{Task, TaskState, Tried};

    use super::Status;
    use crate::card::{Card, Now, TimeZone};

    #[test]
    fn a_task_says_where_it_is_and_what_comes_next() {
        let now = Now {
            at: SystemTime::now(),
            zone: &TimeZone::UTC,
        };
        let said = |state| {
            let status = Status::of(&task(state), None, 0, now);
            (status.name, status.next)
        };
        let expected = |name: &str, next: &str| (name.to_owned(), next.to_owned());
        let queued = expected("Queued", "Next: the agent");
        assert_eq!(said(TaskState::Queued), queued);
        assert_eq!(said(TaskState::NeedsReview), expected("Undecided", ""));
        let works = expected("Working", "Next: the gates");
        assert_eq!(said(TaskState::Running), works);
    }

    #[test]
    fn the_card_and_the_open_task_say_that_a_fix_did_not_help() {
        let now = Now {
            at: SystemTime::now(),
            zone: &TimeZone::UTC,
        };
        let task = Task {
            tried: Some(Tried::NothingChanged),
            state_since: now.at - Duration::from_mins(2),
            reason: "the agent changed nothing".to_owned(),
            ..task(TaskState::Failed)
        };
        let said = "The agent changed nothing, 2m ago";
        assert_eq!(Card::of(&task, now).reason, said);
        assert_eq!(Status::of(&task, None, 0, now).more, said);
    }
}
