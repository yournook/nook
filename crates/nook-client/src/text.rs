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
use nook_core::event::MadeEntry;
use nook_core::next_start::{NextStart, StartReason};
use nook_core::text::is_invisible;
pub use nook_core::text::{lines, one_line};

use crate::clock::Now;

/// What a task says whose agent waits for the user.
pub const WAITS_FOR_YOU: &str = "waits for you";

/// What is said of a step that left something running, if its processes are not known.
pub const NOT_FOUND: &str = "something that Nook could not find";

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
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use nook_core::activity::Activity;
    use nook_core::next_start::{NextStart, StartReason};

    use nook_core::disk_use::{DiskUse, ProjectDiskUse};

    use super::{
        age, disk_use, everything, next_start, next_start_within, project_disk_use, quiet,
    };
    use crate::clock::tests::friday;

    #[test]
    fn what_the_disk_has_says_how_old_the_number_is() {
        let now = UNIX_EPOCH + Duration::from_hours(9);
        let ago = |minutes| now - Duration::from_mins(minutes);
        let disk = DiskUse {
            bytes: 6_100_000_000,
            is_complete: true,
            reclaimable_bytes: Some(5_800_000_000),
            measured_at: ago(3),
        };
        let says = "6.1 GB, up to 5.8 GB can go, 3m ago";
        assert_eq!(disk_use(&disk, now), says);

        let mut project = ProjectDiskUse {
            worktrees: 1,
            incomplete: 1,
            ..ProjectDiskUse::default()
        };
        let says = "1 worktree, not measured yet";
        assert_eq!(project_disk_use(&project, now), says);
        project.incomplete = 0;
        project.bytes = 41_000_000_000;
        project.oldest_measured_at = Some(ago(180));
        let says = "41 GB in 1 worktree, 3h ago";
        assert_eq!(project_disk_use(&project, now), says);
        project.worktrees = 2;
        let says = "41 GB in 2 worktrees, the oldest 3h ago";
        assert_eq!(project_disk_use(&project, now), says);
    }

    #[test]
    fn a_retry_says_in_how_long_it_starts_or_that_it_is_due() {
        let now = friday();
        let said = |at| {
            let why = StartReason::AutoRetry;
            next_start(NextStart { at, why }, now)
        };
        assert_eq!(said(now.at + Duration::from_secs(40)), "retry in 40s");
        assert_eq!(said(now.at + Duration::from_secs(150)), "retry in 2m");
        assert_eq!(said(now.at), "retry due");
        assert_eq!(said(UNIX_EPOCH), "retry due");
    }

    #[test]
    fn a_resume_after_a_limit_says_at_what_time_it_is() {
        let now = friday();
        let said = |at| {
            let why = StartReason::LimitOver;
            next_start(NextStart { at, why }, now)
        };
        assert_eq!(said(now.at + Duration::from_mins(65)), "resumes at 09:05");
        let tomorrow = now.at + Duration::from_hours(24);
        assert_eq!(said(tomorrow), "resumes Sat 08:00");
        // It says when that was, because the clock of the daemon can be another one.
        assert_eq!(said(now.at), "resume due at 08:00");
        let yesterday = now.at - Duration::from_hours(24);
        assert_eq!(said(yesterday), "resume due Jan 14 08:00");
        // No calendar has that year.
        let never = now.at + Duration::from_hours(24 * 4_000_000);
        assert_eq!(said(never), "resumes");
    }

    #[test]
    fn little_room_leaves_the_time_of_a_resume_longest() {
        let now = friday();
        let said = |why, after, room| {
            let at = now.at + after;
            next_start_within(NextStart { at, why }, now, room)
        };
        let hour = Duration::from_hours(1);
        let resume = |after, room| said(StartReason::LimitOver, after, room);
        assert_eq!(resume(hour, 16), "resumes at 09:00");
        assert_eq!(resume(hour, 15), "resumes 09:00");
        assert_eq!(resume(hour, 13), "resumes 09:00");
        assert_eq!(resume(hour, 12), "09:00");
        assert_eq!(resume(hour, 5), "09:00");
        assert_eq!(resume(hour * 24, 14), "Sat 08:00");
        // Nothing is short enough, so whoever shows it cuts it.
        assert_eq!(resume(hour, 4), "resumes at 09:00");

        assert_eq!(resume(Duration::ZERO, 19), "resume due at 08:00");
        assert_eq!(resume(Duration::ZERO, 18), "resume due");
        assert_eq!(said(StartReason::AutoRetry, hour, 3), "retry in 1h");
    }

    #[test]
    fn an_age_is_in_the_largest_whole_unit() {
        let now = UNIX_EPOCH + Duration::from_hours(500_000);
        let ago = |seconds| age(now - Duration::from_secs(seconds), now);

        assert_eq!(ago(0), "0s");
        assert_eq!(ago(40), "40s");
        assert_eq!(ago(59), "59s");
        assert_eq!(ago(60), "1m");
        assert_eq!(ago(12 * 60 + 59), "12m");
        assert_eq!(ago(3599), "59m");
        assert_eq!(ago(3600), "1h");
        assert_eq!(ago(5 * 3600), "5h");
        assert_eq!(ago(86399), "23h");
        assert_eq!(ago(86400), "1d");
        assert_eq!(ago(3 * 86400 + 5), "3d");
        assert_eq!(age(now + Duration::from_secs(90), now), "0s");
    }

    #[test]
    fn a_task_says_how_long_it_is_quiet_from_one_minute_on() {
        let printed = UNIX_EPOCH + Duration::from_hours(1);
        let activity = |last_output| {
            Some(Activity {
                last_output,
                last_operation: None,
                waits_for_user: false,
            })
        };
        let after = |seconds| {
            quiet(
                activity(Some(printed)),
                printed + Duration::from_secs(seconds),
            )
        };

        assert_eq!(after(59), None);
        assert_eq!(after(60).as_deref(), Some("quiet 1m"));
        assert_eq!(after(4 * 60 + 59).as_deref(), Some("quiet 4m"));
        assert_eq!(
            quiet(activity(None), printed + Duration::from_hours(1)),
            None
        );
    }

    #[test]
    fn a_character_that_is_not_shown_is_escaped_where_a_person_has_to_see_everything() {
        for hidden in [
            '\u{ad}',
            '\u{34f}',
            '\u{61c}',
            '\u{115f}',
            '\u{17b4}',
            '\u{180e}',
            '\u{200b}',
            '\u{200d}',
            '\u{202e}',
            '\u{2060}',
            '\u{2067}',
            '\u{2800}',
            '\u{3164}',
            '\u{fe0f}',
            '\u{feff}',
            '\u{ffa0}',
            '\u{fff9}',
            '\u{1bca0}',
            '\u{1d173}',
            '\u{e0041}',
            '\u{e01ef}',
            '\u{1b}',
            '\u{7}',
            '\r',
        ] {
            let expected = format!("a{}b", hidden.escape_unicode());
            assert_eq!(everything(&format!("a{hidden}b")), expected);
        }
        let shown = "\tif x:\n\t\t変更 e\u{301} 👩 \\u{200b}\n";
        assert_eq!(everything(shown), shown);
    }
}
