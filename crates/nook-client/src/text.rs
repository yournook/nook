//! File names, branch names, and messages can come from an agent. A control character in them could
//! rewrite what the terminal shows, for example a Failed as a Passed, so it is escaped. The same
//! goes for the characters that change the direction of the text after them.

use std::iter;
use std::time::SystemTime;

use nook_protocol::activity::Activity;
use nook_protocol::base::BaseStatus;
use nook_protocol::event::{LeftProcess, MadeEntry};
use nook_protocol::next_start::{NextStart, StartReason};
use nook_protocol::task::{Task, Tried};
use nook_protocol::text::is_invisible;
use nook_words::{said_by_daemon, say};

use crate::clock::Now;

pub use nook_protocol::text::{lines, one_line};

#[must_use]
pub fn waits_for_you() -> &'static str {
    say!("waits for you")
}

/// What is said of a step that left something running, if its processes are not known.
#[must_use]
pub fn not_found() -> &'static str {
    say!("something that nook could not find")
}

/// Without the start of the process, nobody can tell it from a later one with its ID, and it was
/// maybe never of the step, so the text says that.
#[must_use]
pub fn left_command(process: &LeftProcess) -> String {
    let command = one_line(&process.command);
    if process.started.is_some() {
        command
    } else {
        say!("{command} (may be another program)", command)
    }
}

#[must_use]
pub fn made_advice() -> &'static str {
    say!(
        "Git does not ignore this. To make it, add these lines to the .gitignore in the root of \
         the repository."
    )
}

#[must_use]
pub fn kept_advice() -> &'static str {
    say!(
        "nook moved this out of the worktree and cannot tell whether you need it, for example \
         because a Git repository was made in it. Move what you need to another place, and delete \
         the rest. nook never does."
    )
}

#[must_use]
pub fn made_rule(made: &MadeEntry) -> &'static str {
    if made.as_a_whole {
        say!("left out, with everything that changes in it")
    } else {
        say!("left out, except for files that change later")
    }
}

/// Only the largest whole unit: `40s`, `12m`, `5h`, `3d`. A time in the future is `0s`.
#[must_use]
pub fn age(since: SystemTime, now: SystemTime) -> String {
    let seconds = now.duration_since(since).map_or(0, |ago| ago.as_secs());
    match seconds {
        0..60 => say!("{seconds}s", seconds),
        60..3600 => say!("{minutes}m", minutes = seconds / 60),
        3600..86400 => say!("{hours}h", hours = seconds / 3600),
        _ => say!("{days}d", days = seconds / 86400),
    }
}

/// That files of an update are left, or how far the base branch here is behind GitHub. `None` if
/// there is nothing to do.
#[must_use]
pub fn about_base(base: &BaseStatus, now: SystemTime) -> Option<String> {
    base.stopped_halfway().or_else(|| behind(base, now))
}

/// With how old that is. `None` if it is not behind.
#[must_use]
pub fn behind(base: &BaseStatus, now: SystemTime) -> Option<String> {
    let (behind, on_github) = (base.behind()?, base.on_github.as_ref()?);
    let age = age(on_github.asked_at, now);
    Some(say!("{behind}, as of {age} ago", behind, age))
}

/// Such as `quiet 4m`, once that is long enough to say so.
#[must_use]
pub fn quiet(activity: Option<Activity>, now: SystemTime) -> Option<String> {
    let quiet = activity?.quiet_for(now)?;
    Some(say!("quiet {time}", time = age(now - quiet, now)))
}

/// Why a task is Failed or in Error. If its last run was to help with that and did not, this says so
/// and when, such as `still fails after the fix, 2m ago · checks failed: "test"`. Without it, that
/// looks as if nothing had happened.
#[must_use]
pub fn why_it_stopped(task: &Task, now: SystemTime) -> String {
    let reason = match task.rejection() {
        // Otherwise, it was rejected before its conversation was lost.
        Some(written) if written == task.reason => written.to_owned(),
        _ => said_by_daemon(&task.reason).into_owned(),
    };
    let time = age(task.state_since, now);
    let tried = match task.did_not_help() {
        None => return reason,
        // That is the reason too.
        Some(Tried::NothingChanged) => {
            return say!("the agent changed nothing, {time} ago", time);
        }
        Some(Tried::Fix) => say!("still fails after the fix, {time} ago", time),
        Some(Tried::Agent) => say!(
            "still fails after another try of the agent, {time} ago",
            time
        ),
        Some(Tried::Conversation) => say!("still fails after the conversation, {time} ago", time),
        Some(Tried::Gates) => say!("still fails after the gates ran again, {time} ago", time),
    };
    format!("{tried} · {reason}")
}

/// Such as `retry in 40s`, or `retry due` once that is over, for example while the project is
/// stopped. The end of a limit can be hours away, so that says when it is: `resumes at 14:05`.
#[must_use]
pub fn next_start(next: NextStart, now: Now<'_>) -> String {
    let is_over = next.at <= now.at;
    match next.why {
        StartReason::AutoRetry if is_over => say!("retry due").to_owned(),
        StartReason::AutoRetry => say!("retry in {time}", time = age(now.at, next.at)),
        StartReason::LimitOver => match now.clock(next.at) {
            Some(time) if !now.is_today(next.at) && is_over => say!("resume due {time}", time),
            Some(time) if !now.is_today(next.at) => say!("resumes {time}", time),
            Some(time) if is_over => say!("resume due at {time}", time),
            Some(time) => say!("resumes at {time}", time),
            None if is_over => say!("resume due").to_owned(),
            None => say!("resumes").to_owned(),
        },
    }
}

/// At most `room` columns, if it can be said in so few. The time of a resume says more than that
/// there is one: `resumes at 14:05`, `resumes 14:05`, `14:05`.
#[must_use]
pub fn next_start_within(next: NextStart, now: Now<'_>, room: usize) -> String {
    let whole = next_start(next, now);
    let shorter = match (next.why, now.clock(next.at)) {
        (StartReason::LimitOver, _) if next.at <= now.at => vec![say!("resume due").to_owned()],
        (StartReason::LimitOver, Some(time)) => vec![say!("resumes {time}", time), time],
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
        Some(with_day) if !now.is_today(time) => {
            say!(" {time}", as "on another day", time = with_day)
        }
        Some(time) => say!(" at {time}", time),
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
