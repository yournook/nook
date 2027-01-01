//! File names, branch names, and messages can come from an agent. A control character in them could
//! rewrite what the terminal shows, for example a Failed as a Passed, so it is escaped. The same
//! goes for the characters that change the direction of the text after them.

use std::iter;
use std::time::SystemTime;

use nook_protocol::activity::Activity;
use nook_protocol::event::{LeftProcess, MadeEntry};
use nook_protocol::next_start::{NextStart, StartReason};
use nook_protocol::task::{Task, Tried};
use nook_protocol::text::is_invisible;

use crate::clock::Now;

pub use nook_protocol::text::{lines, one_line};

pub const WAITS_FOR_YOU: &str = "waits for you";

/// What is said of a step that left something running, if its processes are not known.
pub const NOT_FOUND: &str = "something that nook could not find";

/// Without the start of the process, nobody can tell it from a later one with its ID, and it was
/// maybe never of the step, so the text says that.
#[must_use]
pub fn left_command(process: &LeftProcess) -> String {
    let command = one_line(&process.command);
    if process.started.is_some() {
        command
    } else {
        format!("{command} (may be another program)")
    }
}

pub const MADE_ADVICE: &str = "Git does not ignore this. To make it, add these lines to the \
                               .gitignore in the root of the repository.";

pub const KEPT_ADVICE: &str = "nook moved this out of the worktree and cannot tell whether you \
                               need it, for example because a Git repository was made in it. Move \
                               what you need to another place, and delete the rest. nook never does.";

#[must_use]
pub fn made_rule(made: &MadeEntry) -> &'static str {
    if made.as_a_whole {
        "left out, with everything that changes in it"
    } else {
        "left out, except for files that change later"
    }
}

/// Only the largest whole unit: `40s`, `12m`, `5h`, `3d`. A time in the future is `0s`.
#[must_use]
pub fn age(since: SystemTime, now: SystemTime) -> String {
    let seconds = now.duration_since(since).map_or(0, |ago| ago.as_secs());
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        3600..86400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86400),
    }
}

/// Such as `quiet 4m`, once that is long enough to say so.
#[must_use]
pub fn quiet(activity: Option<Activity>, now: SystemTime) -> Option<String> {
    let quiet = activity?.quiet_for(now)?;
    Some(format!("quiet {}", age(now - quiet, now)))
}

/// Why a task is Failed or in Error. If its last run was to help with that and did not, this says so
/// and when, such as `still fails after the fix, 2m ago · checks failed: "test"`. Without it, that
/// looks as if nothing had happened.
#[must_use]
pub fn why_it_stopped(task: &Task, now: SystemTime) -> String {
    let reason = &task.reason;
    match did_not_help(task, now) {
        // It already says so.
        Some(tried) if tried.starts_with(reason) => tried,
        Some(tried) => format!("{tried} · {reason}"),
        None => reason.clone(),
    }
}

fn did_not_help(task: &Task, now: SystemTime) -> Option<String> {
    let what = match task.did_not_help()? {
        Tried::Fix => "still fails after the fix",
        Tried::Agent => "still fails after another try of the agent",
        Tried::Conversation => "still fails after the conversation",
        Tried::Gates => "still fails after the gates ran again",
        Tried::NothingChanged => "the agent changed nothing",
    };
    Some(format!("{what}, {} ago", age(task.state_since, now)))
}

/// Such as `retry in 40s`, or `retry due` once that is over, for example while the project is
/// stopped. The end of a limit can be hours away, so that says when it is: `resumes at 14:05`.
#[must_use]
pub fn next_start(next: NextStart, now: Now<'_>) -> String {
    let is_over = next.at <= now.at;
    match next.why {
        StartReason::AutoRetry if is_over => "retry due".to_owned(),
        StartReason::AutoRetry => format!("retry in {}", age(now.at, next.at)),
        StartReason::LimitOver => {
            let what = if is_over { "resume due" } else { "resumes" };
            format!("{what}{}", at(next.at, now))
        }
    }
}

/// At most `room` columns, if it can be said in so few. The time of a resume says more than that
/// there is one: `resumes at 14:05`, `resumes 14:05`, `14:05`.
#[must_use]
pub fn next_start_within(next: NextStart, now: Now<'_>, room: usize) -> String {
    let whole = next_start(next, now);
    let shorter = match (next.why, now.clock(next.at)) {
        (StartReason::LimitOver, _) if next.at <= now.at => vec!["resume due".to_owned()],
        (StartReason::LimitOver, Some(time)) => vec![format!("resumes {time}"), time],
        _ => vec![],
    };
    let mut all = iter::once(whole.clone()).chain(shorter);
    all.find(|text| text.len() <= room).unwrap_or(whole)
}

/// To put after a verb: ` at 14:05`, or ` Sat 08:00` on another day. It is empty if no calendar has
/// the time.
#[must_use]
pub fn at(time: SystemTime, now: Now<'_>) -> String {
    match now.clock(time) {
        Some(with_day) if with_day.contains(' ') => format!(" {with_day}"),
        Some(time) => format!(" at {time}"),
        None => String::new(),
    }
}

/// Escapes every character that a terminal does not show, except for line breaks and tabs. This is
/// for what a person has to have seen in full, because an agent reads such characters. Some emoji
/// are made of them, and look worse here.
#[must_use]
pub fn everything(text: &str) -> String {
    let parts = text.split('\t').map(|part| {
        let mut shown = String::new();
        for char in lines(part).chars() {
            if is_invisible(char) {
                shown.extend(char.escape_unicode());
            } else {
                shown.push(char);
            }
        }
        shown
    });
    parts.collect::<Vec<_>>().join("\t")
}

#[cfg(test)]
mod tests;
