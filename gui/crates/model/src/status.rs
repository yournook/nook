//! The line at the top of an open task, in the words of the terminal UI.

use nook_client::text::{quiet, waits_for_you};
use nook_protocol::event::Verdict;
use nook_protocol::pull_request::{HoldChange, MergedBy, Readiness};
use nook_protocol::status::TaskDetails;
use nook_protocol::task::{Task, TaskState};
use nook_words::say;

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
        let next = match first.filter(|_| task.needs_person() && !task.needs_only_merge()) {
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
            total if left == 0 => say!(
                one "{count} reason, all looked at",
                many "{count} reasons, all looked at",
                count = total
            ),
            total => say!(
                one "{count} reason, {left} not looked at",
                many "{count} reasons, {left} not looked at",
                count = total,
                left
            ),
        },
        TaskState::Passed
            if is_approved && task.pull_request.is_none() && task.push_failed.is_none() =>
        {
            match verdict {
                Some(Verdict::Approved {
                    reason: Some(reason),
                }) => say!("Approved by you: {reason}", reason),
                _ => say!("Approved by you").to_owned(),
            }
        }
        _ => reason(task, now, true),
    };
    // It can have changed after the results were read.
    let is_new = |text: &String| !more.to_lowercase().contains(&text.to_lowercase());
    let about = task.about_earlier().filter(is_new);
    let new = task.by_hand.as_ref().and_then(|found| found.note());
    let new = new.filter(is_new);
    let by_itself = read.map_or_default(|(details, _)| details.began_again.clone());
    let more = Some(more).filter(|more| !more.is_empty());
    let said = new.into_iter().chain(more).chain(about);
    let said = said.chain(retries(task));
    let said: Vec<String> = said.chain(by_itself).chain(held_back(task)).collect();
    with_capital(task, &one_line(&said.join(" · ")))
}

/// Before it is ready, nothing else says that Nook will not merge it.
fn held_back(task: &Task) -> Option<String> {
    let merger = task.merger().filter(|_| task.state != TaskState::Passed)?;
    (merger.by == MergedBy::Person && !merger.is_merged).then(|| merger.to_string())
}

/// Only for a task that has stopped: how many retries it had, and why no more come.
fn retries(task: &Task) -> Option<String> {
    let has_stopped = matches!(task.state, TaskState::Failed | TaskState::Error);
    let report = { task.retries.report() }.filter(|_| has_stopped)?;
    let is_new = report.had == 0 && report.same_gate.is_none();
    (!is_new).then(|| say!("retries: {count}", count = report.describe()))
}

fn name_and_next(task: &Task) -> (&'static str, &'static str) {
    let again = if task.next_start().is_some() {
        say!("Next: the agent, by itself")
    } else {
        ""
    };
    match task.state {
        _ if task.is_left_in_the_queue() => (say!("Stuck"), ""),
        TaskState::Waiting if task.needs_person() => (say!("Stuck"), ""),
        TaskState::Waiting => (say!("Waiting"), say!("Next: the agent, once they are done")),
        TaskState::Queued => (say!("Queued"), say!("Next: the agent")),
        TaskState::Running if task.waits_for_user() => (waits_for_you(), ""),
        TaskState::Running if task.interactive => {
            (say!("Talking with you"), say!("Next: the gates"))
        }
        TaskState::Preparing | TaskState::Running => (say!("Working"), say!("Next: the gates")),
        TaskState::Verifying if task.waiting_check.is_some() => (
            say!("The gates wait"),
            say!("Next: you, if anything is found"),
        ),
        TaskState::Verifying => (
            say!("The gates run"),
            say!("Next: you, if anything is found"),
        ),
        TaskState::NeedsReview => (say!("Undecided"), ""),
        TaskState::Passed if task.needs_person() && !task.needs_only_merge() => {
            (say!("Undecided"), "")
        }
        TaskState::Passed => (say!("Ready"), next_of_ready(task)),
        TaskState::Failed if task.rejection().is_some() => (say!("Rejected by you"), again),
        TaskState::Failed => (say!("Failed"), again),
        TaskState::Error => (say!("Stopped"), again),
        TaskState::Cleaned => (say!("Cleaned"), ""),
        TaskState::Dropped => (say!("Dropped"), say!("Resume and retry use its branch")),
        TaskState::Merged => (say!("Merged"), ""),
    }
}

fn next_of_ready(task: &Task) -> &'static str {
    // It was merged, and closing the task failed once.
    if task.not_closed.is_some() {
        return say!("Next: nook tries again to close it");
    }
    if task.about_earlier().is_some() {
        return say!("Next: a pull request, after the merge");
    }
    let can_push = task.commit_to_push().is_ok();
    // It has commits that nook did not push and does not merge, and nothing else is wrong.
    let has_others = matches!(
        task.pull_request_readiness(),
        Readiness::Open(open) if open.has_other_commits
    );
    match task.pull_request {
        Some(_) if can_push => say!("Next: a push to the pull request"),
        None if can_push => say!("Next: a pull request"),
        Some(_) if task.pull_request_to_merge().is_ok() => match task.merger() {
            Some(merger) if merger.by == MergedBy::Nook => say!("Next: nook merges it"),
            Some(merger) if merger.can == Some(HoldChange::Release) => {
                say!("Merge it, or let nook do it")
            }
            _ => say!("Next: the merge"),
        },
        Some(_) if has_others => say!("Merge it on GitHub"),
        Some(_) => say!("It cannot be merged yet"),
        None => "",
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use nook_protocol::event::HoldBy;
    use nook_protocol::pull_request::merger::samples::{
        sample_hold, sample_in_merge_queue, sample_status_to_merge, sample_task_to_merge,
    };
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
    fn a_ready_task_says_who_merges_it() {
        use nook_protocol::event::Event;
        let now = Now {
            at: SystemTime::now(),
            zone: &TimeZone::UTC,
        };
        let said = |task: &Task| {
            let status = Status::of(task, None, 0, now);
            (status.name, status.next)
        };
        let expected = |next: &str| ("Ready".to_owned(), next.to_owned());
        let held = || sample_hold(HoldBy::Person, None);
        let by_nook = sample_task_to_merge([]);
        assert_eq!(said(&by_nook), expected("Next: nook merges it"));
        let released = sample_task_to_merge([held()]);
        assert_eq!(said(&released), expected("Merge it, or let nook do it"));
        assert_eq!(
            Card::of(&released, now).reason,
            "PR ✓ ready: you hold it back, so you merge it"
        );
        let mut without_checks = sample_status_to_merge();
        without_checks.checks.clear();
        let only_you = sample_task_to_merge([Event::PullRequestObserved(Box::new(without_checks))]);
        assert_eq!(said(&only_you), expected("Next: the merge"));
        let queued = sample_task_to_merge([sample_in_merge_queue()]);
        assert_eq!(said(&queued), expected("It cannot be merged yet"));

        let mut works = released;
        works.state = TaskState::Running;
        let more = Status::of(&works, None, 0, now).more;
        assert!(
            more.ends_with("you merge it, because you hold it back"),
            "{more}"
        );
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
