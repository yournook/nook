//! The terminal shows the notification and makes the sound, so that both also work over SSH.
//! `docs/platform-behavior.md` has why the notification is an `OSC 9`.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::time::{Duration, Instant};

use nook_client::clock::Now;
use nook_protocol::cause::CauseKind;
use nook_protocol::config::Notify;
use nook_protocol::task::{Task, TaskId, TaskState};
use nook_words::say;

use crate::card::reason;
use crate::clipboard::osc;
use crate::space::{Space, Spaces};
use crate::text::fit;

/// For how long other tasks are gathered after the first one. The time is fixed, so that a steady
/// stream of tasks cannot hold it up.
const GATHER: Duration = Duration::from_secs(2);

/// In columns. Systems show only a few lines, and terminals drop a sequence that is too long.
const LABEL: usize = 40;
const TITLE: usize = 80;
const REASON: usize = 160;

#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Notifier {
    pub(crate) settings: Notify,
    in_tmux: bool,
    pub(crate) has_focus: Option<bool>,
    /// Each has the number of its space.
    tasks: BTreeSet<(u64, TaskId)>,
    /// Those that Nook merged by itself.
    merged: BTreeSet<(u64, TaskId)>,
    /// Set once the loop has seen the first task.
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

    pub(crate) fn add(&mut self, number: u64, tasks: BTreeSet<TaskId>) {
        self.tasks.extend(tasks.into_iter().map(|id| (number, id)));
    }

    pub(crate) fn add_merged(&mut self, number: u64, task: TaskId) {
        self.merged.insert((number, task));
    }

    pub(crate) fn forget(&mut self, number: u64, id: TaskId) {
        self.tasks.remove(&(number, id));
        if self.tasks.is_empty() && self.merged.is_empty() {
            self.at = None;
        }
    }

    pub(crate) fn time_left(&self, now: Instant) -> Option<Duration> {
        self.at.map(|at| at.saturating_duration_since(now))
    }

    /// Call it after everything that happened was taken in. A task that does not need the user
    /// anymore is left out.
    pub(crate) fn due(&mut self, spaces: &Spaces, now: Instant, clock: Now<'_>) -> Option<Vec<u8>> {
        if self.tasks.is_empty() && self.merged.is_empty()
            || now < *self.at.get_or_insert(now + GATHER)
        {
            return None;
        }
        self.at = None;
        let tasks = std::mem::take(&mut self.tasks);
        let find = |(number, id)| {
            let space = spaces.iter().find(|space| space.number == number)?;
            Some((space, space.live.task(id)?))
        };
        let waiting = tasks.into_iter().filter_map(find);
        let waiting: Vec<_> = waiting.filter(|(_, it)| it.needs_person()).collect();
        let needs_you = match waiting.as_slice() {
            [] => None,
            [(space, overview)] => Some(about(space, overview, clock)),
            several => Some(format!(
                "nook: {}",
                say!(one "{count} task needs you", many "{count} tasks need you", count = several.len())
            )),
        };
        let merged = std::mem::take(&mut self.merged);
        let merged: Vec<_> = merged.into_iter().filter_map(find).collect();
        let merged = match merged.as_slice() {
            [] => None,
            [(space, overview)] => Some(about_merged(space, overview)),
            several => Some(format!(
                "nook: {}",
                say!(one "merged {count} task", many "merged {count} tasks", count = several.len())
            )),
        };
        let has_sound = self.settings.sound && needs_you.is_some();
        let mut bytes = Vec::new();
        if self.settings.desktop && self.has_focus != Some(true) {
            for text in merged.into_iter().chain(needs_you) {
                bytes.extend(osc(&format!("9;{text}"), self.in_tmux).into_bytes());
            }
        }
        if has_sound {
            bytes.push(b'\x07');
        }
        (!bytes.is_empty()).then_some(bytes)
    }
}

/// By the variables `TMUX` and `TERM`. Over SSH, only `TERM` tells.
pub(crate) fn is_tmux(tmux: Option<&OsStr>, term: Option<&OsStr>) -> bool {
    tmux.is_some_and(|tmux| !tmux.is_empty())
        || term.is_some_and(|term| term.as_encoded_bytes().starts_with(b"tmux"))
}

/// It begins with a fixed word, because a terminal can take an `OSC 9` that begins with a number
/// for a command.
fn about(space: &Space, overview: &Task, clock: Now<'_>) -> String {
    let waits = reason(overview, clock);
    let id = overview.id;
    let state = match overview.state {
        TaskState::NeedsReview => say!("task {id} needs review", id),
        TaskState::Failed => say!("task {id} failed", id),
        TaskState::Error => say!("task {id} stopped with an error", id),
        // An agent that waits says no more than that.
        TaskState::Running => format!("{} {waits}", say!("task {id}", id)),
        _ => say!("task {id} needs you", id),
    };
    let why = (overview.state != TaskState::Running).then(|| why(overview, clock));
    let mut text = format!(
        "nook: {} · {state} · {}",
        clean(&space.label, LABEL),
        clean(&overview.title(), TITLE),
    );
    if let Some(why) = why {
        text.push_str(" · ");
        text.push_str(&clean(&why, REASON));
    }
    text
}

fn about_merged(space: &Space, overview: &Task) -> String {
    format!(
        "nook: {} · {} · {}",
        clean(&space.label, LABEL),
        say!("nook merged task {id}", id = overview.id),
        clean(&overview.title(), TITLE),
    )
}

/// What helps is not there: only the daemon knows which of it would be refused.
fn why(overview: &Task, clock: Now<'_>) -> String {
    let causes = overview.causes().into_iter().map(|cause| match cause.kind {
        // The reason of the task says what there is to decide on, and what the agent asks.
        CauseKind::Review => reason(overview, clock),
        _ => cause.describe(),
    });
    let no_resume = overview.no_resume().map(|why| why.to_string());
    causes.chain(no_resume).collect::<Vec<_>>().join(" · ")
}

/// One line without control characters, so that `text` can neither end the sequence that it is put
/// into nor begin another one.
fn clean(text: &str, columns: usize) -> String {
    let words = text.split(|char: char| char.is_control() || char.is_whitespace());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    fit(&words.join(" "), columns)
}

#[cfg(test)]
mod tests;
