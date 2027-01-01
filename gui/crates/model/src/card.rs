//! What the card of a task says, in the words of the terminal UI.

use std::time::SystemTime;

pub use nook_client::clock::{Now, TimeZone};
use nook_client::text::{age, next_start, quiet, waits_for_you};
use nook_protocol::dependency::describe_stuck;
use nook_protocol::hold::without_lack;
use nook_protocol::judgment::first_cause;
use nook_protocol::note::NOTE_LEFT;
use nook_protocol::pull_request::{PullRequestStatus, Readiness, you_decide};
use nook_protocol::queue::Turn;
use nook_protocol::task::{Sign, Task, TaskId, TaskState};
use nook_words::{said_by_daemon, say};

use crate::clean::{one_line, sentence};

/// Color alone never says it, so each has a symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mark {
    Open,
    /// nook runs it, so an app lets it turn.
    Turns,
    /// Somebody else works on it, such as GitHub.
    Goes,
    Good,
    Bad,
    Broken,
    Asks,
    Without,
}

impl Mark {
    /// As long as nothing moves.
    #[must_use]
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Open => "·",
            Self::Turns | Self::Goes => "▸",
            Self::Good => "✓",
            Self::Bad => "✗",
            Self::Broken => "!",
            Self::Asks => "?",
            Self::Without => "-",
        }
    }
}

impl From<Sign> for Mark {
    fn from(sign: Sign) -> Self {
        match sign {
            Sign::Open => Self::Open,
            Sign::Runs => Self::Turns,
            Sign::Good => Self::Good,
            Sign::Bad => Self::Bad,
            Sign::Broken => Self::Broken,
            Sign::Asks => Self::Asks,
            Sign::Without => Self::Without,
        }
    }
}

/// What a color means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tone {
    Quiet,
    /// It waits for the person. Yellow.
    Waits,
    /// It did not pass, or went wrong. Red.
    Stopped,
    /// Green.
    Done,
    /// Blue.
    Works,
    /// The gates. Cyan.
    Checks,
    /// A conversation, and what was merged. Mauve.
    Talks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stage {
    pub name: &'static str,
    pub mark: Mark,
    pub tone: Tone,
}

/// Every text is cleaned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub task: TaskId,
    pub title: String,
    pub mark: Mark,
    pub tone: Tone,
    /// Why it stopped, or what it does now.
    pub reason: String,
    /// The agent, the gates, the person, and the pull request.
    pub stages: [Stage; 4],
    /// How long it has been in its state.
    pub age: String,
    pub needs_you: bool,
    pub issue: Option<u64>,
    /// nook made the task because of the label of the issue.
    pub by_label: bool,
    pub pull_request: Option<u64>,
    /// Counted from 1.
    pub run: u32,
}

impl Card {
    /// The reason leaves out the number of the pull request, which `pull_request` has.
    #[must_use]
    pub fn of(task: &Task, now: Now<'_>) -> Self {
        let (mark, tone) = standing(task);
        Self {
            task: task.id,
            title: one_line(&task.title()),
            mark,
            tone,
            reason: reason(task, now, false),
            stages: stages(task),
            age: age(task.state_since, now.at),
            needs_you: task.needs_person(),
            issue: task.issue.as_ref().map(|issue| issue.number),
            by_label: task.by_label,
            pull_request: task.pull_request.as_ref().map(|open| open.number),
            run: task.runs,
        }
    }
}

/// The states of a task that works share one mark, and the tone says which of them it is.
#[must_use]
pub fn standing(task: &Task) -> (Mark, Tone) {
    let sign = task.progress().task;
    let tone = match task.state {
        _ if sign == Sign::Asks => Tone::Waits,
        TaskState::Running if task.interactive => Tone::Talks,
        TaskState::Preparing | TaskState::Running => Tone::Works,
        TaskState::Verifying => Tone::Checks,
        TaskState::Failed | TaskState::Error => Tone::Stopped,
        TaskState::Passed => Tone::Done,
        TaskState::Merged => Tone::Talks,
        _ => Tone::Quiet,
    };
    (sign.into(), tone)
}

#[must_use]
pub fn stages(task: &Task) -> [Stage; 4] {
    let stage = |name, mark| Stage {
        name,
        mark,
        tone: match mark {
            Mark::Good => Tone::Done,
            Mark::Bad | Mark::Broken => Tone::Stopped,
            Mark::Asks => Tone::Waits,
            Mark::Turns | Mark::Goes => Tone::Works,
            Mark::Open | Mark::Without => Tone::Quiet,
        },
    };
    let pull_request = match task.pull_request_readiness() {
        Readiness::Merged => stage(say!("PR"), Mark::Good),
        Readiness::NeedsYou(_) => stage(say!("PR"), Mark::Asks),
        Readiness::Open(open) if open.waits() => stage(say!("PR"), Mark::Goes),
        Readiness::Open(open) if open.can_be_merged() => stage(say!("PR"), Mark::Good),
        // A rule of GitHub or a commit that nook did not push stops the merge.
        Readiness::Open(_) => Stage {
            tone: Tone::Waits,
            ..stage(say!("PR"), Mark::Open)
        },
        Readiness::NotPushed => stage(say!("PR"), Mark::Open),
    };
    let progress = task.progress();
    [
        stage(say!("Agent"), progress.agent.into()),
        stage(say!("Gates"), progress.gates.into()),
        stage(
            say!("You", as "the step of the person"),
            progress.person.into(),
        ),
        pull_request,
    ]
}

/// In one cleaned line.
#[must_use]
pub fn reason(task: &Task, now: Now<'_>, names_pull_request: bool) -> String {
    let said = reason_of_state(task, now, names_pull_request);
    // First, because everything else is about the commit from before.
    let new = task.by_hand.as_ref().and_then(|found| found.note());
    let said = new.map_or(said.clone(), |new| format!("{new} · {said}"));
    with_capital(task, &one_line(&said))
}

/// The name of a gate stays as it is, and so does what the person wrote.
pub(crate) fn with_capital(task: &Task, said: &str) -> String {
    let is_from_person = match task.state {
        TaskState::Passed => task.previous_state == Some(TaskState::NeedsReview),
        TaskState::Dropped => !task.by_label,
        _ => task.rejection() == Some(task.reason.as_str()),
    };
    let gate = task.waiting_check.as_ref().map(|gate| &gate.name);
    let own = is_from_person.then_some(&task.reason);
    let stays = |name: &String| said.starts_with(name.as_str()) && !said.ends_with("by the user");
    if gate.into_iter().chain(own).any(stays) {
        return said.to_owned();
    }
    // The note of the agent stays as it is too.
    if task.note.is_some() && task.state == TaskState::NeedsReview {
        return said.to_owned();
    }
    sentence(said)
}

fn reason_of_state(task: &Task, now: Now<'_>, names_pull_request: bool) -> String {
    let with_quiet = |text: String| match quiet(task.activity, now.at) {
        Some(quiet) => format!("{text} · {quiet}"),
        None => text,
    };
    if task.is_left_in_the_queue() {
        return you_decide().to_owned();
    }
    match task.state {
        TaskState::Preparing => say!("setup").to_owned(),
        TaskState::Running if task.waits_for_user() => waits_for_you().to_owned(),
        TaskState::Running if task.interactive => with_quiet(say!("talking with you").to_owned()),
        TaskState::Running => with_quiet(task.solves_conflict_with().map_or_else(
            || say!("the agent works").to_owned(),
            |it| {
                say!(
                    "the agent solves the conflict with {tasks}",
                    tasks = it.whose()
                )
            },
        )),
        TaskState::Verifying => match (&task.waiting_check, &task.running_check) {
            (Some(waiting), _) => waiting.to_string(),
            (None, Some(gate)) => with_quiet(say!(
                "gate {number} of {total}: {gate}",
                number = gate.number,
                total = gate.total,
                gate = gate.name
            )),
            (None, None) => TaskState::Verifying.words().to_owned(),
        },
        TaskState::NeedsReview => first_and_others(task),
        // Why it stopped comes first. The details have the note.
        TaskState::Failed | TaskState::Error => {
            let parts = [
                task.note.as_ref().map(|_| say!("note").to_owned()),
                task.start_failed.as_ref().map(ToString::to_string),
                task.no_resume().map(|why| why.to_string()),
                Some(match task.rejection() {
                    // Otherwise, it was rejected before its conversation was lost.
                    Some(written) if written == task.reason => written.to_owned(),
                    _ => of_daemon(&task.reason),
                }),
                task.next_start().map(|next| next_start(next, now)),
            ];
            parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
        }
        TaskState::Waiting => match task.open_conflict() {
            Some(conflict) => conflict.to_string(),
            None => describe_stuck(&task.held_back_by, &task.blocked_by, task.stuck_behind()),
        },
        // Known now, while the reason is from when it was queued.
        TaskState::Queued => {
            let same_files = task.turn.as_deref().and_then(Turn::same_files_hold);
            { same_files.map(|hold| hold.to_string()) }
                .or_else(|| Some(of_daemon(&task.no_room.as_ref()?.reason)))
                .unwrap_or_else(|| of_daemon(&without_lack(&task.reason)))
        }
        TaskState::Cleaned | TaskState::Dropped | TaskState::Merged => of_daemon(&task.reason),
        TaskState::Passed => reason_of_passed(task, now.at, names_pull_request),
    }
}

fn of_daemon(said: &str) -> String {
    said_by_daemon(said).into_owned()
}

/// How many others there are is said as ` +2`. A note goes before the first cause, wherever it is
/// among them.
fn first_and_others(task: &Task) -> String {
    let (first, mut others) = first_cause(&task.reason);
    let text = match &task.note {
        None => of_daemon(first),
        Some(note) if first.starts_with(NOTE_LEFT) => say!("Note: {note}", note),
        Some(note) => {
            others -= usize::from(others > 0 && task.reason.contains(NOTE_LEFT));
            format!("{} · {}", say!("Note: {note}", note), of_daemon(first))
        }
    };
    if others > 0 {
        format!("{text} +{others}")
    } else {
        text
    }
}

fn reason_of_passed(task: &Task, now: SystemTime, names_pull_request: bool) -> String {
    if let Some(about) = task.about_earlier() {
        return about;
    }
    let Some(open) = &task.pull_request else {
        return match &task.push_failed {
            Some(failed) => say!("no PR: {why}", why = failed.told()),
            None => of_daemon(&task.reason),
        };
    };
    let name = if names_pull_request {
        say!("PR #{number}", number = open.number)
    } else {
        say!("PR").to_owned()
    };
    let changed_nothing = task.previous_state == Some(TaskState::Running) && !task.interactive;
    let text = match task.pull_request_readiness() {
        Readiness::NeedsYou(problems) => {
            let problem = problems
                .first()
                .map_or_else(String::new, ToString::to_string);
            if changed_nothing {
                say!("the agent changed nothing, {name} {problem}", name, problem)
            } else {
                say!("{name} {state}", as "of a pull request", name, state = problem)
            }
        }
        Readiness::Open(how) => {
            say!("{name} {state}", as "of a pull request", name, state = how)
        }
        Readiness::NotPushed | Readiness::Merged => {
            let status = task.pull_request_status.as_ref();
            match &task.push_failed {
                Some(failed) => {
                    let why = failed.told();
                    say!("{name} lacks the last commit: {why}", name, why)
                }
                None if status.is_some_and(PullRequestStatus::is_in_merge_queue) => {
                    say!(
                        "{name} lacks the last commit and is in the merge queue",
                        name
                    )
                }
                None => say!("{name} lacks the last commit", name),
            }
        }
    };
    // GitHub cannot be asked now.
    match &task.pull_request_unreachable {
        Some(since) => say!(
            "{text}, as of {time} ago",
            text,
            time = age(since.last_answer, now)
        ),
        None => text,
    }
}
