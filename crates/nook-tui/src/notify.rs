//! Telling a user who looks elsewhere that a task needs them.
//!
//! The terminal shows the notification and makes the sound, so that both also work over
//! SSH. `docs/platform-behavior.md` has what each terminal does with them, and why the
//! notification is an `OSC 9`.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::time::{Duration, Instant};

use nook_client::clock::Now;
use nook_core::cause::CauseKind;
use nook_core::config::Notify;
use nook_core::retry_stop::RetryStop;
use nook_core::task::{Task, TaskId, TaskState};

use crate::card::{needs_you, reason, title};
use crate::clipboard::osc;
use crate::retry_stop::sentence_of;
use crate::space::{Space, Spaces};
use crate::text::fit;

/// How long to wait for other tasks after the first one, to tell about all of them at
/// once. The time is fixed, so that a steady stream of tasks cannot hold it up.
const GATHER: Duration = Duration::from_secs(2);

/// The most columns of each part of a notification. Systems show only a few lines, and
/// terminals drop a sequence that is too long.
const LABEL: usize = 40;
const TITLE: usize = 80;
const REASON: usize = 160;

/// Gathers the tasks that begin to need the user, and makes what is sent to the
/// terminal about them.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Notifier {
    pub(crate) settings: Notify,
    in_tmux: bool,
    /// Whether the terminal has the focus, or `None` as long as it has not said so.
    pub(crate) has_focus: Option<bool>,
    /// The tasks to tell about, each with the number of its space.
    tasks: BTreeSet<(u64, TaskId)>,
    /// The spaces to tell about because their automatic retries were stopped.
    retry_stops: BTreeSet<u64>,
    /// When to tell about them, once the loop has seen the first one.
    at: Option<Instant>,
}

impl Notifier {
    pub(crate) fn new(settings: Notify, in_tmux: bool) -> Self {
        Self {
            settings,
            in_tmux,
            ..Self::default()
        }
    }

    /// Takes in that `tasks` of the space `number` began to need the user.
    pub(crate) fn add(&mut self, number: u64, tasks: BTreeSet<TaskId>) {
        self.tasks.extend(tasks.into_iter().map(|id| (number, id)));
    }

    /// Takes in that the automatic retries of the space `number` were stopped.
    pub(crate) fn add_retry_stop(&mut self, number: u64) {
        self.retry_stops.insert(number);
    }

    /// Takes in that the user looks at task `id` of the space `number`.
    pub(crate) fn forget(&mut self, number: u64, id: TaskId) {
        self.tasks.remove(&(number, id));
        if self.has_nothing() {
            self.at = None;
        }
    }

    fn has_nothing(&self) -> bool {
        self.tasks.is_empty() && self.retry_stops.is_empty()
    }

    /// How long it is until something is due, if anything will be.
    pub(crate) fn time_left(&self, now: Instant) -> Option<Duration> {
        self.at.map(|at| at.saturating_duration_since(now))
    }

    /// What to send to the terminal now, if anything. Call it after everything that
    /// happened was taken in. A task that does not need the user anymore is left out, and so is a
    /// project whose retries somebody allowed again.
    pub(crate) fn due(&mut self, spaces: &Spaces, now: Instant, clock: Now<'_>) -> Option<Vec<u8>> {
        if self.has_nothing() || now < *self.at.get_or_insert(now + GATHER) {
            return None;
        }
        self.at = None;
        let tasks = std::mem::take(&mut self.tasks);
        let waiting: Vec<(&Space, &Task)> = tasks
            .into_iter()
            .filter_map(|(number, id)| {
                let space = spaces.iter().find(|space| space.number == number)?;
                let overview = space.live.task(id)?;
                (needs_you(overview)).then_some((space, overview))
            })
            .collect();
        let retry_stops = std::mem::take(&mut self.retry_stops);
        let stopped = spaces.iter().filter(|it| retry_stops.contains(&it.number));
        let stopped = stopped.filter_map(|space| Some((space, space.live.retry_stop()?)));
        let stopped = about_retry_stops(&stopped.collect::<Vec<_>>());
        let text = match (stopped, waiting.as_slice()) {
            (None, []) => return None,
            (None, [(space, overview)]) => about(space, overview, clock),
            (None, several) => format!("nook: {} tasks need you", several.len()),
            (Some(stopped), []) => stopped,
            // The retry that failed last is often one of them.
            (Some(stopped), [_]) => format!("{stopped} · 1 task needs you"),
            (Some(stopped), several) => format!("{stopped} · {} tasks need you", several.len()),
        };
        let mut bytes = Vec::new();
        if self.settings.desktop && self.has_focus != Some(true) {
            bytes.extend(osc(&format!("9;{text}"), self.in_tmux).into_bytes());
        }
        if self.settings.sound {
            bytes.push(b'\x07');
        }
        (!bytes.is_empty()).then_some(bytes)
    }
}

/// Whether the terminal is tmux, by the variables `TMUX` and `TERM`. Over SSH, only
/// `TERM` tells.
pub(crate) fn is_tmux(tmux: Option<&OsStr>, term: Option<&OsStr>) -> bool {
    tmux.is_some_and(|tmux| !tmux.is_empty())
        || term.is_some_and(|term| term.as_encoded_bytes().starts_with(b"tmux"))
}

/// That the automatic retries of these projects were stopped, and why if it is one. It begins with
/// a fixed word like [`about`].
fn about_retry_stops(stopped: &[(&Space, RetryStop)]) -> Option<String> {
    Some(match stopped {
        [] => return None,
        [(space, stop)] => format!(
            "nook: {} · {}",
            clean(&space.label, LABEL),
            clean(&sentence_of(*stop), REASON),
        ),
        several => {
            let count = several.len();
            format!("nook: the automatic retries of {count} projects are stopped")
        }
    })
}

/// The project, the task, and why it needs the user. It begins with a fixed word,
/// because a terminal can take an `OSC 9` that begins with a number for a command.
fn about(space: &Space, overview: &Task, clock: Now<'_>) -> String {
    let waits = reason(overview, clock);
    let state = match overview.state {
        TaskState::NeedsReview => "needs review",
        TaskState::Failed => "failed",
        TaskState::Error => "stopped with an error",
        // An agent that waits says no more than that.
        TaskState::Running => waits.as_str(),
        _ => "needs you",
    };
    let why = (overview.state != TaskState::Running).then(|| why(overview, clock));
    let mut text = format!(
        "nook: {} · task {} {state} · {}",
        clean(&space.label, LABEL),
        overview.id,
        clean(title(overview), TITLE),
    );
    if let Some(why) = why {
        text.push_str(" · ");
        text.push_str(&clean(&why, REASON));
    }
    text
}

/// Each cause, and why Nook does not resume the task by itself. What helps is not there: only the
/// daemon knows which of it would be refused.
fn why(overview: &Task, clock: Now<'_>) -> String {
    let causes = overview.causes().into_iter().map(|cause| match cause.kind {
        // The reason of the task says what there is to decide on, and what the agent asks.
        CauseKind::Review => reason(overview, clock),
        _ => cause.describe(),
    });
    let no_resume = overview.no_resume().map(|why| why.to_string());
    causes.chain(no_resume).collect::<Vec<_>>().join(" · ")
}

/// `text` on one line of at most `columns` columns and without control characters, so
/// that it can neither end the sequence that it is put into nor begin another one.
fn clean(text: &str, columns: usize) -> String {
    let words = text.split(|char: char| char.is_control() || char.is_whitespace());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    fit(&words.join(" "), columns)
}

#[cfg(test)]
mod tests;
