//! What to show first of a task, and the one button that stands out. The reasons, their order, and
//! what helps are those of [`TaskReport::needs_you`](nook_protocol::status::TaskReport::needs_you).

use nook_client::text::why_it_stopped;
use nook_protocol::cause::{Cause, CauseKind, NeedsYou, Place};
use nook_protocol::event::{Signal, Subject};
use nook_protocol::note::NOTE_LEFT;
use nook_protocol::pull_request::PullRequestStatus;
use nook_protocol::reason::thing::{Why, things, things_to_approve};
use nook_protocol::reason::{ReasonId, StandsOut, next_unseen};
use nook_protocol::status::TaskDetails;
use nook_protocol::task::Task;
use nook_words::{Language, said_by_daemon, say, with_language};

use crate::action::{Do, Step, possible, that_help};
use crate::card::Now;
use crate::clean::{everything, one_line, sentence};
use crate::details::{name_of_step, of_run};

mod reading;

pub use reading::{Attempt, Reading};

const GITHUB: &str = "https://github.com/";

/// A file, a gate, or something else to look at, with every reason that is about it, see
/// [`things`]. Every text is cleaned, except for the paths and steps that a request needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thing {
    /// In the order of the daemon, and at least one.
    pub whys: Vec<Said>,
    /// Which file, gate, or branch it is.
    pub about: Option<String>,
    /// What shows it best is first. An app shows that one large.
    pub evidence: Vec<Evidence>,
}

/// One reason why the task needs the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub id: ReasonId,
    /// Why it stopped. The largest text on the screen.
    pub title: String,
    /// What is special about it, without the title and what the thing is.
    pub says: Option<String>,
    pub line: Option<u32>,
    /// The place of what shows it among the [`evidence`](Thing::evidence).
    pub evidence: usize,
    /// As the daemon has it.
    detail: Option<String>,
}

impl Said {
    /// As [`says`](Self::says). If that is why the task stopped, also whether it was tried to help
    /// with it since, and when.
    #[must_use]
    pub fn says_now(&self, task: &Task, now: Now<'_>) -> Option<String> {
        if self.detail.as_ref() == Some(&task.reason) {
            let why = sentence(&why_it_stopped(task, now.at));
            return Some(one_line(&everything(&why)));
        }
        self.says.clone()
    }
}

impl Thing {
    /// The reasons in one line, each title once.
    #[must_use]
    pub fn title(&self) -> String {
        let mut titles: Vec<&str> = Vec::new();
        for why in &self.whys {
            if !titles.contains(&why.title.as_str()) {
                titles.push(&why.title);
            }
        }
        titles.join(", ")
    }

    /// Whether the person has looked at it with all of its reasons, on whatever device.
    #[must_use]
    pub fn was_seen(&self, task: &Task) -> bool {
        self.whys.iter().all(|why| task.was_seen(&why.id))
    }

    /// Whether the changes of a file show it. They have its path above them.
    #[must_use]
    pub fn is_file(&self) -> bool {
        matches!(self.evidence.first(), Some(Evidence::File { .. }))
    }

    /// Whether the reasons are about more than one line, so that a person goes from one to another.
    #[must_use]
    pub fn has_lines(&self) -> bool {
        let mut lines = self.whys.iter().filter_map(|why| why.line);
        let first = lines.next();
        lines.any(|line| Some(line) != first)
    }

    /// Whether they have a reason in common. One of them can have more since.
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        let mut whys = self.whys.iter();
        whys.any(|why| other.whys.iter().any(|it| it.id == why.id))
    }

    /// A file without a line is shown at the first line that another reason is about.
    fn lead_to(&mut self, first: Option<u32>) {
        for evidence in &mut self.evidence {
            if let Evidence::File { line, .. } = evidence {
                *line = line.or(first);
            }
        }
    }

    fn join(mut self, other: Self) -> Self {
        let place = self
            .evidence
            .iter()
            .position(|own| *own == other.evidence[0]);
        let place = place.unwrap_or(self.evidence.len());
        for evidence in other.evidence {
            if !self.evidence.contains(&evidence) {
                self.evidence.push(evidence);
            }
        }
        let whys = other.whys.into_iter();
        self.whys.extend(whys.map(|why| Said {
            evidence: place,
            ..why
        }));
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Evidence {
    /// The changes of a file, see [`Machine::file`](crate::Machine::file).
    File {
        path: String,
        line: Option<u32>,
    },
    /// Only the changes of these, see [`Machine::files`](crate::Machine::files).
    Files {
        paths: Vec<String>,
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
            Self::Files { paths } => one_line(&paths.join(", ")),
            Self::Changes => say!("What the task changed").to_owned(),
            Self::Log { name, .. } => say!("Log of {name}", name),
            Self::Text { title, .. } => title.clone(),
            Self::Page { .. } => say!("Page on GitHub").to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    /// The run that the person sees, for [`Machine::approve`](crate::Machine::approve).
    pub run: u32,
    /// What matters most is first. Empty if the task needs nobody.
    pub things: Vec<Thing>,
    /// What goes on is first.
    pub steps: Vec<Step>,
    /// The pull request on GitHub.
    pub page: Option<String>,
}

/// The one button that stands out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lead<'a> {
    /// With the notes on lines. So many were written about what is shown.
    Reject {
        notes: usize,
    },
    /// To the thing with this place, which was not seen.
    Next {
        thing: usize,
    },
    Do(&'a Step),
}

impl Lead<'_> {
    /// For the button.
    #[must_use]
    pub fn name(self) -> String {
        match self {
            Self::Reject { notes } => say!(
                one "Reject with {count} note",
                many "Reject with {count} notes",
                count = notes
            ),
            Self::Next { .. } => say!("Next to look at").to_owned(),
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
            Some(needs_you) => {
                that_help(task, needs_you, things_to_approve(&details.signals).len())
            }
            None => possible(task),
        };
        let page = details.pull_request.as_ref().map(|open| open.url.clone());
        Self {
            run: details.runs,
            things: needs_you.map_or_else(Vec::new, |it| to_look_at(details, it)),
            steps,
            page: page.filter(|url| url.starts_with(GITHUB)),
        }
    }

    /// Whether the person has looked at each thing.
    #[must_use]
    pub fn seen(&self, task: &Task) -> Vec<bool> {
        self.things.iter().map(|it| it.was_seen(task)).collect()
    }

    /// How many were not seen.
    #[must_use]
    pub fn left(&self, task: &Task) -> usize {
        self.seen(task).iter().filter(|seen| !**seen).count()
    }

    /// The first one after `current` that was not seen, and around the end.
    #[must_use]
    pub fn next_unseen(&self, current: Option<usize>, task: &Task) -> Option<usize> {
        next_unseen(&self.seen(task), current)
    }

    /// `current` is the thing that is shown, if one is.
    #[must_use]
    pub fn lead(&self, current: Option<usize>, task: &Task) -> Option<Lead<'_>> {
        let (notes, can_reject) = (task.new_notes(), self.has(Do::Reject));
        match StandsOut::of(notes, can_reject, &self.seen(task), current) {
            StandsOut::Reject { notes } => Some(Lead::Reject { notes }),
            StandsOut::Next { thing } => Some(Lead::Next { thing }),
            StandsOut::GoOn => {
                let first = self.steps.iter().find(|step| step.goes_on)?;
                first.by.map(|_| Lead::Do(first))
            }
        }
    }

    #[must_use]
    pub fn has(&self, by: Do) -> bool {
        self.steps.iter().any(|step| step.by == Some(by))
    }
}

/// Whether something happened to the task, so that its details have to be read again. What its agent
/// does just now is not in the details, but that it waits for an answer is. What a person wrote on
/// lines and has looked at is known without them.
#[must_use]
pub fn has_news(before: &Task, now: &Task) -> bool {
    let in_details = |task: &Task| Task {
        activity: None,
        line_notes: Vec::new(),
        seen_reasons: Vec::new(),
        ..task.clone()
    };
    before.waits_for_user() != now.waits_for_user() || in_details(before) != in_details(now)
}

/// Whether the `details` say why the `task` needs a person as it is now.
#[must_use]
pub fn is_current(task: &Task, details: &TaskDetails) -> bool {
    let read = &details.task;
    if (read.id, read.state, details.runs) != (task.id, task.state, task.runs) {
        return false;
    }
    let read = read.needs_you.as_deref().map_or(&[][..], |it| &it.causes);
    // The details are from the daemon, so they are in English.
    let now = with_language(Language::English, || task.causes());
    let is_same = |(now, read): (&Cause, &Cause)| {
        // Only the details know more than that the task needs a review, or that a gate failed.
        let known = match read.kind {
            kind if kind.is_about_signals() => CauseKind::Review,
            CauseKind::GateTimedOut => CauseKind::GateFailed,
            kind => kind,
        };
        now.kind == known && now.detail == read.detail
    };
    now.len() == read.len() && now.iter().zip(read).all(is_same)
}

/// What a reason without the others would be. [`things`] says which ones are about the same.
fn to_look_at(details: &TaskDetails, needs_you: &NeedsYou) -> Vec<Thing> {
    let each = |why| match why {
        Why::Signal(signal) => of_signal(details, signal),
        Why::Cause(cause, _) => {
            let places = cause.look_at.iter().map(|place| of_place(details, place));
            let mut places: Vec<(Evidence, bool)> = places.collect();
            // What a text can only name comes after what can be shown.
            places.sort_by_key(|(_, is_shown)| !is_shown);
            let places = places.into_iter().map(|(evidence, _)| evidence);
            of_cause(details, cause, together(places.collect()))
        }
    };
    let things = things(details, needs_you).into_iter().filter_map(|whys| {
        let mut same: Vec<Thing> = whys.into_iter().map(each).collect();
        let first = same.iter().find_map(|it| it.whys[0].line);
        for it in &mut same {
            it.lead_to(first);
        }
        same.into_iter().reduce(Thing::join)
    });
    things.collect()
}

/// Several files are shown at once, as those of a commit are.
fn together(evidence: Vec<Evidence>) -> Vec<Evidence> {
    let (mut paths, mut others) = (Vec::new(), Vec::new());
    for it in &evidence {
        match it {
            Evidence::File { path, .. } => paths.push(path.clone()),
            other => others.push(other.clone()),
        }
    }
    if paths.len() < 2 {
        return evidence;
    }
    others.insert(0, Evidence::Files { paths });
    others
}

fn of_cause(details: &TaskDetails, cause: &Cause, mut evidence: Vec<Evidence>) -> Thing {
    let status = details.pull_request_status.as_ref();
    if let Some(said) = status.and_then(|status| on_github(cause.kind, status)) {
        evidence.insert(0, said);
    }
    let merger = details.task.merge.merger.as_ref();
    // The daemon wrote the detail in English.
    let why_you = merger.filter(|_| cause.kind == CauseKind::YouMerge);
    let why_you = why_you.map(ToString::to_string);
    let detail = why_you.as_deref().or(cause.detail.as_deref());
    let detail = detail.filter(|it| !it.trim().is_empty());
    let detail = detail.map(|detail| {
        let is_name = matches!(
            cause.kind,
            CauseKind::CiFailed | CauseKind::ChangesRequested
        );
        let said = match cause.kind {
            _ if is_name => detail.to_owned(),
            // The words of the person.
            CauseKind::Rejected => sentence(detail),
            _ => sentence(&said_by_daemon(detail)),
        };
        (detail.trim().contains('\n'), everything(&said))
    });
    if let Some((true, whole)) = &detail {
        evidence.push(Evidence::Text {
            title: say!("The whole reason").to_owned(),
            text: whole.clone(),
        });
    }
    if evidence.is_empty() {
        let text = detail.as_ref().map(|(_, whole)| whole.clone());
        evidence.push(Evidence::Text {
            title: say!("Why").to_owned(),
            text: text.unwrap_or_else(|| sentence(cause.kind.text())),
        });
    }
    let (about, line) = match &evidence[0] {
        Evidence::File { path, line } => (Some(one_line(path)), *line),
        _ => (None, None),
    };
    Thing {
        whys: vec![Said {
            id: ReasonId::of_cause(details, cause),
            title: sentence(cause.kind.text()),
            says: detail.map(|(_, whole)| one_line(&whole)),
            line,
            evidence: 0,
            detail: cause.detail.clone(),
        }],
        about,
        evidence,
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
        title: say!("What the reviewers wrote").to_owned(),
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
            let log = { details.logs.iter() }.find(|log| files.first() == Some(&log.stdout));
            let name = log.map_or_else(|| one_line(name), |log| name_of_step(&log.step, &log.name));
            let name = of_run(&name, run.unwrap_or(1));
            if let Some(log) = log {
                let step = log.step.clone();
                return (Evidence::Log { step, name }, true);
            }
            let files = files.iter().map(|file| one_line(&file.to_string_lossy()));
            let files = files.collect::<Vec<_>>().join("\n");
            let text = format!(
                "{}\n\n{files}",
                say!("It is in this file on the computer of the task:")
            );
            says(&say!("Log of {name}", name), text)
        }
        Place::File { path, line } => {
            let (path, line) = (path.clone(), *line);
            (Evidence::File { path, line }, true)
        }
        Place::Message { run } => match message(details, *run) {
            Some(evidence) => (evidence, true),
            None => says(
                say!("Last message"),
                say!("The agent left no message.").to_owned(),
            ),
        },
        Place::Diff => (Evidence::Changes, true),
        Place::Page { url } if url.starts_with(GITHUB) => {
            (Evidence::Page { url: url.clone() }, false)
        }
        Place::Page { url } => says(say!("Page"), one_line(url)),
        Place::Worktree { path } => says(say!("Worktree"), one_line(&path.to_string_lossy())),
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
            (say!("Note of the agent"), text)
        }
        (None, Some(message)) => (say!("Last message"), message.text.clone()),
        (None, None) => return None,
    };
    Some(Evidence::Text {
        title: of_run(title, run),
        text: everything(&text),
    })
}

fn of_signal(details: &TaskDetails, signal: &Signal) -> Thing {
    let detail = one_line(&said_by_daemon(&signal.detail));
    let text = |title: &str, text: String| {
        let title = title.to_owned();
        Evidence::Text { title, text }
    };
    let why = || text(say!("Why"), sentence(&detail));
    let about = match &signal.subject {
        None
        | Some(
            Subject::Agent { .. }
            | Subject::MovedTests { .. }
            | Subject::Refs { .. }
            | Subject::Note { .. },
        ) => None,
        Some(Subject::Check { name }) => Some(one_line(name)),
        Some(Subject::File { path, .. }) => Some(one_line(path)),
        Some(subject @ Subject::Ref { .. }) => Some(one_line(&subject.to_string())),
    };
    let evidence = match &signal.subject {
        Some(Subject::File { path, line }) if has_changed(details, path) => Evidence::File {
            path: path.clone(),
            line: *line,
        },
        Some(Subject::Check { name }) => log_of_gate(details, name).unwrap_or_else(why),
        Some(Subject::Note { run }) => message(details, *run).unwrap_or_else(why),
        Some(Subject::Ref { name, old, new }) => {
            let held = |value: &Option<String>| {
                let nothing = || say!("nothing", as "before or after a change").to_owned();
                value.clone().unwrap_or_else(nothing)
            };
            let before = say!("Before  {commit}", commit = held(old));
            let after = say!("After   {commit}", commit = held(new));
            let changed = format!("{before}\n{after}");
            text(&one_line(name), everything(&changed))
        }
        Some(Subject::Refs { refs }) => {
            let refs = refs.iter().map(ToString::to_string).collect::<Vec<_>>();
            text(
                say!("Changed branches and tags"),
                everything(&refs.join("\n")),
            )
        }
        Some(Subject::MovedTests { tests }) => {
            let tests = tests.iter().map(ToString::to_string).collect::<Vec<_>>();
            let why = say!("nook cannot tell whether the files that they are in now are compiled.");
            let moved = format!("{why}\n\n{}", tests.join("\n"));
            text(say!("Moved tests"), everything(&moved))
        }
        Some(Subject::File { .. } | Subject::Agent { .. }) | None => why(),
    };
    let note = signal.detail.strip_prefix(NOTE_LEFT).map(one_line);
    let special = || Some(sentence(&one_line(&signal.special()?)));
    let line = match &evidence {
        Evidence::File { line, .. } => *line,
        _ => None,
    };
    Thing {
        whys: vec![Said {
            id: ReasonId::of_signal(signal),
            title: signal.kind.words().to_owned(),
            says: note.or_else(special),
            line,
            evidence: 0,
            detail: None,
        }],
        about,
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
