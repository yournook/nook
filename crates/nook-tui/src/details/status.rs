//! What a task is, and what to do next, at the top of its details.

use nook_client::clock::Now;
use nook_client::text::{WAITS_FOR_YOU, quiet};
use nook_protocol::event::Verdict;
use nook_protocol::status::TaskDetails;
use nook_protocol::task::{Task, TaskState};

use super::item::{Item, ItemId, Show, Tone};
use super::signals::Looked;
use super::{Details, Section, section};
use crate::by_hand::{NEXT, note};
use crate::card::{has_other_commits, on_its_own, reason, standing};
use crate::keys::fill;
use crate::motion::Mark;
use crate::text::sentence;
use crate::then::Then;
use crate::ui_settings::Keys;

/// Where a task stands, on one line.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Status {
    pub(crate) mark: Mark,
    pub(crate) name: String,
    pub(crate) more: String,
    /// What comes next. It can have text from GitHub in it.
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
                let plural = if total == 1 { "" } else { "s" };
                match (total, left) {
                    // The results were not read yet.
                    (0, _) => String::new(),
                    (_, 0) => format!("{total} reason{plural}, all looked at"),
                    _ => format!("{total} reason{plural}, {left} not looked at"),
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
        // It can have changed after the results were read, and is said here for every state.
        let about = { overview.about_earlier() }.filter(|about| !more.contains(about));
        let found = note(overview);
        let new = found.clone().filter(|new| !more.contains(new));
        let more = Some(more).filter(|more| !more.is_empty());
        let results = details.reading.results.iter();
        let by_itself = results.flat_map(|results| results.details.began_again.clone());
        let said = new.into_iter().chain(more).chain(about);
        let said: Vec<String> = said.chain(retries(overview)).chain(by_itself).collect();
        let (name, next) = name_and_next(overview);
        let is_put_off = found.filter(|_| overview.next_start().is_none());
        let next = match Then::of(details, overview, looked, false, keys) {
            Some(then) => then.next(),
            None => fill(keys, is_put_off.map_or(next, |_| NEXT)),
        };
        Self {
            mark: standing(overview).0,
            name: sentence(name),
            more: on_its_own(overview, &said.join(" · ")),
            next,
        }
    }
}

/// How many automatic retries a task had that has stopped, and why no more come, once there is
/// something to say about them.
fn retries(overview: &Task) -> Option<String> {
    let has_stopped = matches!(overview.state, TaskState::Failed | TaskState::Error);
    let report = { overview.retries.report() }.filter(|_| has_stopped)?;
    let is_new = report.had == 0 && report.same_gate.is_none();
    (!is_new).then(|| format!("retries: {}", report.describe()))
}

/// How it is called where a task stands, and what comes next, in a few words. What comes next for a
/// task that needs the user is what [`Then`] says. The text is for [`fill`].
fn name_and_next(overview: &Task) -> (&'static str, &'static str) {
    let again = if overview.next_start().is_some() {
        "Next: the agent, by itself"
    } else {
        ""
    };
    match overview.state {
        _ if overview.is_left_in_the_queue() => ("Stuck", ""),
        TaskState::Waiting if overview.needs_person() => ("Stuck", ""),
        TaskState::Waiting => ("Waiting", "Next: the agent, once they are done"),
        TaskState::Queued => ("Queued", "Next: the agent"),
        TaskState::Running if overview.waits_for_user() => (WAITS_FOR_YOU, ""),
        TaskState::Running if overview.interactive => ("Talking with you", "Next: the gates"),
        TaskState::Preparing | TaskState::Running => ("Working", "Next: the gates"),
        TaskState::Verifying if overview.waiting_check.is_some() => {
            ("The gates wait", "Next: you, if anything is found")
        }
        TaskState::Verifying => ("The gates run", "Next: you, if anything is found"),
        TaskState::NeedsReview => ("Undecided", ""),
        TaskState::Passed if overview.needs_person() => ("Undecided", ""),
        TaskState::Passed => ("Ready", next_of_ready(overview)),
        TaskState::Failed if overview.rejection().is_some() => ("Rejected by you", again),
        TaskState::Failed => ("Failed", again),
        TaskState::Error => ("Stopped", again),
        TaskState::Cleaned => ("Cleaned", ""),
        TaskState::Dropped => ("Dropped", "Resume and retry use its branch"),
        TaskState::Merged => ("Merged", ""),
    }
}

/// What comes next for a task that is ready and does not need the user.
pub(super) fn next_of_ready(overview: &Task) -> &'static str {
    // It was merged, and closing the task failed once.
    if overview.not_closed.is_some() {
        return "Next: nook tries again to close it";
    }
    if overview.about_earlier().is_some() {
        return "Next: a pull request, after the merge";
    }
    let can_push = overview.commit_to_push().is_ok();
    match overview.pull_request {
        Some(_) if can_push => "Next: a push to the pull request",
        None if can_push => "Next: a pull request",
        Some(_) if overview.pull_request_to_merge().is_ok() => "<merge> merges it",
        Some(_) if has_other_commits(overview) => "<page> opens GitHub, to merge it there",
        Some(_) => "It cannot be merged yet",
        None => "",
    }
}

/// Why Nook could not push the task or open its pull request, if that happened.
pub(super) fn not_pushed(details: &TaskDetails) -> Option<Section> {
    let failed = details.push_failed.as_ref()?;
    let title = if details.pull_request.is_some() {
        "Not pushed"
    } else {
        "No pull request"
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
