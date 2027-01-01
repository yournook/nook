//! What to show first of a task, and the one button that stands out. The reasons, their order, and
//! what helps are those of [`TaskReport::needs_you`](nook_protocol::status::TaskReport::needs_you).

use nook_client::text::why_it_stopped;
use nook_protocol::cause::{Cause, CauseKind, NeedsYou, Place};
use nook_protocol::event::{Signal, Subject};
use nook_protocol::note::NOTE_LEFT;
use nook_protocol::pull_request::{PullRequestCheckOutcome, PullRequestStatus, ReviewVerdict};
use nook_protocol::status::TaskDetails;
use nook_protocol::task::Task;
use serde::{Deserialize, Serialize};

use crate::action::{Do, Step, possible, that_help};
use crate::card::Now;
use crate::clean::{everything, one_line, sentence};
use crate::notes::Notes;

mod reading;
mod seen;

pub use reading::{Attempt, Reading};
pub use seen::Seen;

const GITHUB: &str = "https://github.com/";

/// As it is remembered once it was seen. The same reason of another run is not seen.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ReasonId(String);

/// Every text is cleaned, except for the paths and steps that a request needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reason {
    pub id: ReasonId,
    /// Why it stopped. The largest text on the screen.
    pub title: String,
    /// Which file, gate, or branch it is about.
    pub about: Option<String>,
    /// More about it, in a sentence.
    pub says: Option<String>,
    /// What shows it best is first. An app shows that one large.
    pub evidence: Vec<Evidence>,
}

impl Reason {
    /// As [`says`](Self::says). If that is why the task stopped, also whether it was tried to help
    /// with it since, and when.
    #[must_use]
    pub fn says_now(&self, task: &Task, now: Now<'_>) -> Option<String> {
        let says = self.says.clone()?;
        let shown = |text: &str| sentence(&one_line(&everything(text)));
        if says == shown(&task.reason) {
            Some(shown(&why_it_stopped(task, now.at)))
        } else {
            Some(says)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Evidence {
    /// The changes of a file, see [`Machine::file`](crate::Machine::file).
    File {
        path: String,
        line: Option<u32>,
    },
    /// All changes, see [`Machine::diff`](crate::Machine::diff).
    Changes,
    /// See [`Machine::log`](crate::Machine::log).
    Log {
        step: String,
        name: String,
    },
    Text {
        title: String,
        text: String,
    },
    /// On GitHub. An app opens it only if the person asks for it.
    Page {
        url: String,
    },
}

impl Evidence {
    #[must_use]
    pub fn title(&self) -> String {
        match self {
            Self::File { path, line: None } => one_line(path),
            Self::File {
                path,
                line: Some(line),
            } => format!("{}:{line}", one_line(path)),
            Self::Changes => "What the task changed".to_owned(),
            Self::Log { name, .. } => format!("Log of {name}"),
            Self::Text { title, .. } => title.clone(),
            Self::Page { .. } => "Page on GitHub".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    /// The run that the person sees, for [`Machine::approve`](crate::Machine::approve).
    pub run: u32,
    commit: Option<String>,
    /// What matters most is first. Empty if the task needs nobody.
    pub reasons: Vec<Reason>,
    /// What goes on is first.
    pub steps: Vec<Step>,
    /// The pull request on GitHub.
    pub page: Option<String>,
}

/// The one button that stands out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lead<'a> {
    /// With the notes on lines, and how many there are.
    Reject {
        notes: usize,
    },
    /// To the reason with this place, which was not seen.
    Next {
        reason: usize,
    },
    Do(&'a Step),
}

impl Lead<'_> {
    /// For the button.
    #[must_use]
    pub fn name(self) -> String {
        match self {
            Self::Reject { notes: 1 } => "Reject with 1 note".to_owned(),
            Self::Reject { notes } => format!("Reject with {notes} notes"),
            Self::Next { .. } => "Next to look at".to_owned(),
            Self::Do(step) => step.name.clone(),
        }
    }
}

impl Review {
    /// The `details` can be from before the last news of the `task`, see [`is_current`]. The reasons
    /// are then those from before, and no step is there that the daemon has to agree to.
    #[must_use]
    pub fn of(task: &Task, details: &TaskDetails) -> Self {
        let needs_you = details.task.needs_you.as_deref();
        let is_current = is_current(task, details);
        let steps = match needs_you.filter(|_| is_current) {
            Some(needs_you) => that_help(task, needs_you, details.signals.len()),
            None => possible(task),
        };
        let page = details.pull_request.as_ref().map(|open| open.url.clone());
        Self {
            run: details.runs,
            commit: details.commit.clone(),
            reasons: needs_you.map_or_else(Vec::new, |it| reasons(details, it)),
            steps,
            page: page.filter(|url| url.starts_with(GITHUB)),
        }
    }

    /// The first one after `current` that was not seen, and around the end.
    #[must_use]
    pub fn next_unseen(
        &self,
        current: Option<usize>,
        is_seen: impl Fn(&Reason) -> bool,
    ) -> Option<usize> {
        let count = self.reasons.len();
        let start = current.map_or(0, |at| at + 1);
        let all = (0..count).map(|after| (start + after) % count);
        let mut others = all.filter(|&at| Some(at) != current);
        others.find(|&at| !is_seen(&self.reasons[at]))
    }

    /// `current` is the reason that is shown, if one is.
    #[must_use]
    pub fn lead(
        &self,
        current: Option<usize>,
        notes: &Notes,
        is_seen: impl Fn(&Reason) -> bool,
    ) -> Option<Lead<'_>> {
        if !notes.is_empty() && self.has(Do::Reject) {
            return Some(Lead::Reject { notes: notes.len() });
        }
        if let Some(reason) = self.next_unseen(current, is_seen) {
            return Some(Lead::Next { reason });
        }
        let first = self.steps.iter().find(|step| step.goes_on)?;
        first.by.map(|_| Lead::Do(first))
    }

    #[must_use]
    pub fn has(&self, by: Do) -> bool {
        self.steps.iter().any(|step| step.by == Some(by))
    }
}

/// Whether something happened to the task, so that its details have to be read again. What its agent
/// does just now is not in the details, but that it waits for an answer is.
#[must_use]
pub fn has_news(before: &Task, now: &Task) -> bool {
    let without_activity = |task: &Task| Task {
        activity: None,
        ..task.clone()
    };
    before.waits_for_user() != now.waits_for_user()
        || without_activity(before) != without_activity(now)
}

/// Whether the `details` say why the `task` needs a person as it is now.
#[must_use]
pub fn is_current(task: &Task, details: &TaskDetails) -> bool {
    let read = &details.task;
    if (read.id, read.state, details.runs) != (task.id, task.state, task.runs) {
        return false;
    }
    let read = read.needs_you.as_deref().map_or(&[][..], |it| &it.causes);
    let now = task.causes();
    let is_same = |(now, read): (&Cause, &Cause)| {
        // Only the details know more than that the task needs a review, or that a gate failed.
        let known = match read.kind {
            kind if is_about_signals(kind) => CauseKind::Review,
            CauseKind::GateTimedOut => CauseKind::GateFailed,
            kind => kind,
        };
        now.kind == known && now.detail == read.detail
    };
    now.len() == read.len() && now.iter().zip(read).all(is_same)
}

fn is_about_signals(kind: CauseKind) -> bool {
    matches!(
        kind,
        CauseKind::Review
            | CauseKind::NoteLeft
            | CauseKind::NothingChanged
            | CauseKind::ResultChanged
    )
}

/// Each signal to decide about is a reason of its own.
fn reasons(details: &TaskDetails, needs_you: &NeedsYou) -> Vec<Reason> {
    let mut reasons: Vec<Reason> = Vec::new();
    for cause in &needs_you.causes {
        let places = cause.look_at.iter().map(|place| of_place(details, place));
        let mut places: Vec<(Evidence, bool)> = places.collect();
        // What a text can only name comes after what can be shown.
        places.sort_by_key(|(_, is_shown)| !is_shown);
        let places = places.into_iter().map(|(evidence, _)| evidence);
        if is_about_signals(cause.kind) && !details.signals.is_empty() {
            let signals = details.signals.iter();
            reasons.extend(signals.map(|signal| of_signal(details, signal)));
        } else {
            reasons.push(of_cause(details, cause, places.collect()));
        }
    }
    reasons
}

/// A reason is remembered by everything that was said about it.
fn id_of(parts: &impl Serialize) -> ReasonId {
    ReasonId(serde_json::to_string(parts).unwrap_or_default())
}

fn of_cause(details: &TaskDetails, cause: &Cause, mut evidence: Vec<Evidence>) -> Reason {
    let status = details.pull_request_status.as_ref();
    if let Some(said) = status.and_then(|status| on_github(cause.kind, status)) {
        evidence.insert(0, said);
    }
    let detail = cause.detail.as_deref().filter(|it| !it.trim().is_empty());
    let detail = detail.map(|detail| {
        let is_name = matches!(
            cause.kind,
            CauseKind::CiFailed | CauseKind::ChangesRequested
        );
        let capital = |text: &str| {
            if is_name {
                text.to_owned()
            } else {
                sentence(text)
            }
        };
        (detail.trim().contains('\n'), capital(&everything(detail)))
    });
    if let Some((true, whole)) = &detail {
        evidence.push(Evidence::Text {
            title: "The whole reason".to_owned(),
            text: whole.clone(),
        });
    }
    if evidence.is_empty() {
        let text = detail.as_ref().map(|(_, whole)| whole.clone());
        evidence.push(Evidence::Text {
            title: "Why".to_owned(),
            text: text.unwrap_or_else(|| sentence(&cause.text)),
        });
    }
    // The next jobs and reviews can fail or say the same again.
    let of_github = status.map(|status| sources(cause.kind, status));
    Reason {
        id: id_of(&(cause.kind, &cause.detail, of_github)),
        title: sentence(&one_line(&cause.text)),
        about: None,
        says: detail.map(|(_, whole)| one_line(&whole)),
        evidence,
    }
}

fn sources(kind: CauseKind, status: &PullRequestStatus) -> Vec<String> {
    match kind {
        CauseKind::CiFailed => {
            let failed = { status.checks.iter() }
                .filter(|check| check.outcome == PullRequestCheckOutcome::Failed);
            failed
                .map(|check| format!("{:?} {:?}", check.job, check.url))
                .collect()
        }
        CauseKind::ChangesRequested => {
            let asks = { status.reviews.iter() }
                .filter(|review| review.verdict == ReviewVerdict::ChangesRequested);
            asks.map(|review| review.id.clone()).collect()
        }
        _ => Vec::new(),
    }
}

/// What the reviewers wrote, if that is what it is about.
fn on_github(kind: CauseKind, status: &PullRequestStatus) -> Option<Evidence> {
    if kind != CauseKind::ChangesRequested || status.comments.is_empty() {
        return None;
    }
    let comments = status.comments.iter().map(|comment| {
        let place = match (&comment.path, comment.line) {
            (Some(path), Some(line)) => format!("  {}:{line}", one_line(path)),
            (Some(path), None) => format!("  {}", one_line(path)),
            (None, _) => String::new(),
        };
        let author = one_line(&comment.author);
        format!("{author}{place}\n{}", everything(&comment.body))
    });
    Some(Evidence::Text {
        title: "What the reviewers wrote".to_owned(),
        text: comments.collect::<Vec<_>>().join("\n\n"),
    })
}

/// Also returns whether that shows what is there. Otherwise it says where that is.
fn of_place(details: &TaskDetails, place: &Place) -> (Evidence, bool) {
    let says = |title: &str, text: String| {
        let title = title.to_owned();
        (Evidence::Text { title, text }, false)
    };
    match place {
        Place::Log { name, run, files } => {
            let name = of_run(&one_line(name), run.unwrap_or(1));
            let log = { details.logs.iter() }.find(|log| files.first() == Some(&log.stdout));
            if let Some(log) = log {
                let step = log.step.clone();
                return (Evidence::Log { step, name }, true);
            }
            let files = files.iter().map(|file| one_line(&file.to_string_lossy()));
            let files = files.collect::<Vec<_>>().join("\n");
            let text = format!("It is in this file on the computer of the task:\n\n{files}");
            says(&format!("Log of {name}"), text)
        }
        Place::File { path, line } => {
            let (path, line) = (path.clone(), *line);
            (Evidence::File { path, line }, true)
        }
        Place::Message { run } => match message(details, *run) {
            Some(evidence) => (evidence, true),
            None => says("Last message", "The agent left no message.".to_owned()),
        },
        Place::Diff => (Evidence::Changes, true),
        Place::Page { url } if url.starts_with(GITHUB) => {
            (Evidence::Page { url: url.clone() }, false)
        }
        Place::Page { url } => says("Page", one_line(url)),
        Place::Worktree { path } => says("Worktree", one_line(&path.to_string_lossy())),
    }
}

/// The note of a run, or else its last message.
fn message(details: &TaskDetails, run: u32) -> Option<Evidence> {
    let report = details.agent_runs.iter().find(|report| report.run == run)?;
    let (title, text) = match (&report.note, &report.last_message) {
        (Some(note), _) => {
            let caveat = note
                .caveat()
                .map(|caveat| format!("({})\n\n", sentence(&caveat)));
            let text = caveat.unwrap_or_default() + &note.text;
            ("Note of the agent", text)
        }
        (None, Some(message)) => ("Last message", message.text.clone()),
        (None, None) => return None,
    };
    Some(Evidence::Text {
        title: of_run(title, run),
        text: everything(&text),
    })
}

fn of_run(name: &str, run: u32) -> String {
    if run > 1 {
        format!("{name}, run {run}")
    } else {
        name.to_owned()
    }
}

fn of_signal(details: &TaskDetails, signal: &Signal) -> Reason {
    let detail = one_line(&signal.detail);
    let text = |title: &str, text: String| {
        let title = title.to_owned();
        Evidence::Text { title, text }
    };
    let why = || text("Why", sentence(&detail));
    let about = match &signal.subject {
        None
        | Some(
            Subject::Agent { .. }
            | Subject::MovedTests { .. }
            | Subject::Refs { .. }
            | Subject::Note { .. },
        ) => None,
        Some(Subject::Check { name }) => Some(one_line(name)),
        Some(subject @ (Subject::File { .. } | Subject::Ref { .. })) => {
            Some(one_line(&subject.to_string()))
        }
    };
    let evidence = match &signal.subject {
        Some(Subject::File { path, line }) if has_changed(details, path) => Evidence::File {
            path: path.clone(),
            line: *line,
        },
        Some(Subject::Check { name }) => log_of_gate(details, name).unwrap_or_else(why),
        Some(Subject::Note { run }) => message(details, *run).unwrap_or_else(why),
        Some(Subject::Ref { name, old, new }) => {
            let held = |value: &Option<String>| value.clone().unwrap_or("nothing".to_owned());
            let changed = format!("Before  {}\nAfter   {}", held(old), held(new));
            text(&one_line(name), everything(&changed))
        }
        Some(Subject::Refs { refs }) => {
            let refs = refs.iter().map(ToString::to_string).collect::<Vec<_>>();
            text("Changed branches and tags", everything(&refs.join("\n")))
        }
        Some(Subject::MovedTests { tests }) => {
            let tests = tests.iter().map(ToString::to_string).collect::<Vec<_>>();
            let why = "nook cannot tell whether the files that they are in now are compiled.";
            let moved = format!("{why}\n\n{}", tests.join("\n"));
            text("Moved tests", everything(&moved))
        }
        Some(Subject::File { .. } | Subject::Agent { .. }) | None => why(),
    };
    let note = detail.strip_prefix(NOTE_LEFT);
    Reason {
        id: id_of(signal),
        title: sentence(&signal.kind.as_str().replace('_', " ")),
        about,
        says: Some(note.map_or_else(|| sentence(&detail), str::to_owned)),
        evidence: vec![evidence],
    }
}

fn has_changed(details: &TaskDetails, path: &str) -> bool {
    let mut files = details.diff.iter().flat_map(|diff| &diff.files);
    files.any(|file| file.path == path)
}

fn log_of_gate(details: &TaskDetails, name: &str) -> Option<Evidence> {
    let run = details.checked_run();
    let mut checks = details.checks.iter();
    let check = checks.rfind(|check| check.run == run && check.result.name == name)?;
    let log = details.logs.iter().find(|log| log.step == check.step)?;
    Some(Evidence::Log {
        step: log.step.clone(),
        name: one_line(name),
    })
}

#[cfg(test)]
mod tests;
