use std::time::{Duration, UNIX_EPOCH};

use nook_core::activity::Activity;
use nook_core::next_start::{NextStart, StartReason};

use nook_core::disk_use::{DiskUse, ProjectDiskUse};
use nook_core::event::LeftProcess;

use super::{
    age, disk_use, everything, left_command, next_start, next_start_within, one_line,
    project_disk_use, quiet,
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
fn a_process_that_nobody_can_tell_from_another_one_says_so() {
    let mut process = LeftProcess {
        pid: 97,
        command: "node\n\u{1b}[31mred".to_owned(),
        started: Some("Fri Dec 25 09:01:02 2026".to_owned()),
    };
    let command = one_line(&process.command);
    assert_eq!(left_command(&process), command);

    process.started = None;
    let said = format!("{command} (may be another program)");
    assert_eq!(left_command(&process), said);
    assert!(!said.contains(['\n', '\u{1b}']));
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
