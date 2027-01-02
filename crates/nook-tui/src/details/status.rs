use nook_client::clock::Now;
use nook_client::text::{one_line, quiet, waits_for_you};
use nook_protocol::event::Verdict;
use nook_protocol::pull_request::{HoldChange, MergedBy};
use nook_protocol::status::TaskDetails;
use nook_protocol::task::{Task, TaskState};
use nook_words::say;

use super::item::{Item, ItemId, Show, Tone};
use super::signals::Looked;
use super::{Details, Section, section};
use crate::by_hand::{self, note};
use crate::card::{has_other_commits, on_its_own, reason, standing};
use crate::keys::fill;
use crate::motion::Mark;
use crate::text::sentence;
use crate::then::Then;
use nook_client::ui_settings::Keys;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Status {
    pub(crate) mark: Mark,
    pub(crate) name: String,
    pub(crate) more: String,
    pub(crate) next: String,
}

impl Status {
    pub(crate) fn of(
        overview: &Task,
        details: &Details,
        looked: &Looked,
        now: Now<'_>,
        keys: &Keys,
    ) -> Self {
        let approved = || {
            overview.previous_state == Some(TaskState::NeedsReview)
                // A conversation that changed nothing leaves the approval as it was.
                || matches!(details.verdict(), Some(Verdict::Approved { .. }))
        };
        let more = match overview.state {
            TaskState::Running if overview.interactive || overview.waits_for_user() => {
                quiet(overview.activity, now.at).unwrap_or_default()
            }
            TaskState::NeedsReview => {
                let (total, left) = details.signals(looked);

                match (total, left) {
                    // The results were not read yet.
                    (0, _) => String::new(),
                    (_, 0) => {
                        say!(one "{count} reason, all looked at", many "{count} reasons, all looked at", count = total)
                    }
                    _ => {
                        say!(one "{count} reason, {left} not looked at", many "{count} reasons, {left} not looked at", count = total, left)
                    }
                }
            }
            TaskState::Passed
                if overview.pull_request.is_none()
                    && overview.push_failed.is_none()
                    && approved() =>
            {
                details.approval()
            }
            _ => reason(overview, now),
        };
        // It can have changed after the results were read.
        let about = { overview.about_earlier() }.filter(|about| !more.contains(about));
        let found = note(overview);
        let new = found.clone().filter(|new| !more.contains(new));
        let more = Some(more).filter(|more| !more.is_empty());
        let results = details.reading.results.iter();
        let by_itself = results.flat_map(|results| results.details.began_again.clone());
        let said = new.into_iter().chain(more).chain(about);
        let said: Vec<String> = { said.chain(retries(overview)).chain(by_itself) }
            .chain(held_back(overview))
            .collect();
        let (name, next) = name_and_next(overview);
        let is_put_off = found.filter(|_| overview.next_start().is_none());
        let next = match Then::of(details, overview, looked, false, keys) {
            Some(_) if overview.needs_only_merge() => fill(keys, next),
            Some(then) => then.next(),
            None => fill(keys, is_put_off.map_or(next, |_| by_hand::next())),
        };
        Self {
            mark: standing(overview).0,
            name: sentence(name),
            more: on_its_own(overview, &said.join(" · ")),
            next,
        }
    }
}

/// Only for a task that has stopped: how many retries it had, and why no more come.
fn retries(overview: &Task) -> Option<String> {
    let has_stopped = matches!(overview.state, TaskState::Failed | TaskState::Error);
    let report = { overview.retries.report() }.filter(|_| has_stopped)?;
    let is_new = report.had == 0 && report.same_gate.is_none();
    (!is_new).then(|| say!("retries: {retries}", retries = report.describe()))
}

/// Before it is ready, nothing else says that Nook will not merge it.
fn held_back(overview: &Task) -> Option<String> {
    let merger = { overview.merger() }.filter(|_| overview.state != TaskState::Passed)?;
    (merger.by == MergedBy::Person && !merger.is_merged).then(|| one_line(&merger.to_string()))
}

/// What comes next for a task that needs the user is what [`Then`] says. The text is for [`fill`].
fn name_and_next(overview: &Task) -> (&'static str, &'static str) {
    let again = if overview.next_start().is_some() {
        say!("Next: the agent, by itself")
    } else {
        ""
    };
    match overview.state {
        _ if overview.is_left_in_the_queue() => (say!("Stuck"), ""),
        TaskState::Waiting if overview.needs_person() => (say!("Stuck"), ""),
        TaskState::Waiting => (say!("Waiting"), say!("Next: the agent, once they are done")),
        TaskState::Queued => (say!("Queued"), say!("Next: the agent")),
        TaskState::Running if overview.waits_for_user() => (waits_for_you(), ""),
        TaskState::Running if overview.interactive => {
            (say!("Talking with you"), say!("Next: the gates"))
        }
        TaskState::Preparing | TaskState::Running => (say!("Working"), say!("Next: the gates")),
        TaskState::Verifying if overview.waiting_check.is_some() => (
            say!("The gates wait"),
            say!("Next: you, if anything is found"),
        ),
        TaskState::Verifying => (
            say!("The gates run"),
            say!("Next: you, if anything is found"),
        ),
        TaskState::NeedsReview => (say!("Undecided"), ""),
        TaskState::Passed if overview.needs_person() && !overview.needs_only_merge() => {
            (say!("Undecided"), "")
        }
        TaskState::Passed => (say!("Ready"), next_of_ready(overview)),
        TaskState::Failed if overview.rejection().is_some() => (say!("Rejected by you"), again),
        TaskState::Failed => (say!("Failed"), again),
        TaskState::Error => (say!("Stopped"), again),
        TaskState::Cleaned => (say!("Cleaned"), ""),
        TaskState::Dropped => (say!("Dropped"), say!("Resume and retry use its branch")),
        TaskState::Merged => (say!("Merged"), ""),
    }
}

/// What comes next for a task that is ready and does not need the user.
pub(super) fn next_of_ready(overview: &Task) -> &'static str {
    // It was merged, and closing the task failed once.
    if overview.not_closed.is_some() {
        return say!("Next: nook tries again to close it");
    }
    if overview.about_earlier().is_some() {
        return say!("Next: a pull request, after the merge");
    }
    let can_push = overview.commit_to_push().is_ok();
    match overview.pull_request {
        Some(_) if can_push => say!("Next: a push to the pull request"),
        None if can_push => say!("Next: a pull request"),
        Some(_) if overview.pull_request_to_merge().is_ok() => match overview.merger() {
            Some(merger) if merger.by == MergedBy::Nook => say!("Next: nook merges it"),
            Some(merger) if merger.can == Some(HoldChange::Release) => {
                say!("<merge> merges it, <hold_merge> lets nook do it")
            }
            _ => say!("<merge> merges it"),
        },
        Some(_) if has_other_commits(overview) => say!("<page> opens GitHub, to merge it there"),
        Some(_) => say!("It cannot be merged yet"),
        None => "",
    }
}

pub(super) fn not_pushed(details: &TaskDetails) -> Option<Section> {
    let failed = details.push_failed.as_ref()?;
    let title = if details.pull_request.is_some() {
        say!("Not pushed")
    } else {
        say!("No pull request")
    };
    let item = Item {
        title: title.to_owned(),
        ..Item::new(
            ItemId::Reason,
            sentence(&failed.told()),
            Show::Text(sentence(&failed.told())),
        )
    };
    Some(section(title, Tone::Waits, vec![item]))
}
