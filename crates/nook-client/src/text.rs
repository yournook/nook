//! Printing text that nook did not write, and the words that its clients share.
//!
//! File names, branch names, and messages can come from an agent. A control
//! character in them could rewrite what the terminal shows, for example a Failed
//! as a Passed, so it is escaped. The same goes for the characters that change
//! the direction of the text after them.

use std::iter;
use std::time::SystemTime;

use nook_core::activity::Activity;
use nook_core::disk_use::{DiskUse, ProjectDiskUse};
use nook_core::event::{LeftProcess, MadeEntry};
use nook_core::next_start::{NextStart, StartReason};
use nook_core::text::is_invisible;
pub use nook_core::text::{lines, one_line};

use crate::clock::Now;

/// What a task says whose agent waits for the user.
pub const WAITS_FOR_YOU: &str = "waits for you";

/// What is said of a step that left something running, if its processes are not known.
pub const NOT_FOUND: &str = "something that Nook could not find";

/// The command of a process that a step left running. Without its start, nobody can tell it from a
/// later one with its ID, and it was maybe never of the step, so it says that.
#[must_use]
pub fn left_command(process: &LeftProcess) -> String {
    let command = one_line(&process.command);
    if process.started.is_some() {
        command
    } else {
        format!("{command} (may be another program)")
    }
}

/// What can be done about what the setup of a task made.
pub const MADE_ADVICE: &str = "Git does not ignore this. To make it, add these lines to the \
                               .gitignore in the root of the repository.";

/// What can be done about the output that Nook moved out of a worktree and kept.
pub const KEPT_ADVICE: &str = "Nook moved this out of the worktree and cannot tell whether you \
                               need it, for example because a Git repository was made in it. Move \
                               what you need to another place, and delete the rest. Nook never does.";

/// Until when `made` is no part of the change.
#[must_use]
pub fn made_rule(made: &MadeEntry) -> &'static str {
    if made.as_a_whole {
        "left out, with everything that changes in it"
    } else {
        "left out, except for files that change later"
    }
}

/// How long ago `since` was, in the largest whole unit: `40s`, `12m`, `5h`,
/// `3d`. A time in the future is `0s`.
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

/// What a worktree takes on the disk and how old that number is, such as
/// `6.1 GB, up to 5.8 GB can go, 3m ago`.
#[must_use]
pub fn disk_use(disk: &DiskUse, now: SystemTime) -> String {
    format!("{}, {} ago", disk.describe(), age(disk.measured_at, now))
}

/// The same for all worktrees of a project, such as
/// `41 GB in 8 worktrees, up to 38 GB can go, the oldest 3h ago`.
#[must_use]
pub fn project_disk_use(disk: &ProjectDiskUse, now: SystemTime) -> String {
    let said = disk.describe();
    let Some(oldest) = disk.oldest_measured_at else {
        return said;
    };
    let which = if disk.worktrees > 1 {
        "the oldest "
    } else {
        ""
    };
    format!("{said}, {which}{} ago", age(oldest, now))
}

/// How long what does `activity` has given no sign, such as `quiet 4m`, once that is long
/// enough to say so.
#[must_use]
pub fn quiet(activity: Option<Activity>, now: SystemTime) -> Option<String> {
    let quiet = activity?.quiet_for(now)?;
    Some(format!("quiet {}", age(now - quiet, now)))
}

/// What Nook starts by itself next, and in how long: `retry in 40s`. It is `retry due` once
/// that is over, for example while the project is stopped. The end of a limit can be hours away,
/// so that says when it is: `resumes at 14:05`.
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

/// The same in at most `room` columns, if it can be said in so few. The time of a resume says more
/// than that there is one: `resumes at 14:05`, `resumes 14:05`, `14:05`.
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

/// When `time` is, to put it after a verb: ` at 14:05`, or ` Sat 08:00` on another day. It is empty
/// if no calendar has the time.
#[must_use]
pub fn at(time: SystemTime, now: Now<'_>) -> String {
    match now.clock(time) {
        Some(with_day) if with_day.contains(' ') => format!(" {with_day}"),
        Some(time) => format!(" at {time}"),
        None => String::new(),
    }
}

/// `text` with its line breaks and tabs, and with every other character escaped that a
/// terminal does not show. For what a person has to have seen in full, because an agent reads
/// such characters. Some emoji are made of them, and look worse here.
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
