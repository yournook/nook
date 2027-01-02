use std::time::{Duration, UNIX_EPOCH};

use nook_protocol::activity::Activity;
use nook_protocol::base::samples::base;
use nook_protocol::base::{LeftFile, Unfinished};
use nook_protocol::event::LeftProcess;
use nook_protocol::next_start::{NextStart, StartReason};
use nook_protocol::retry::auto::samples::sample_retries;
use nook_protocol::task::samples::task;
use nook_protocol::task::{BeforeResume, Task, TaskState, Tried};

use nook_words::{Language, with_language};

use super::{
    about_base, age, at, everything, left_command, next_start, next_start_within, one_line, quiet,
    why_it_stopped,
};
use crate::clock::tests::friday;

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
fn why_a_task_stopped_says_what_did_not_help_and_when() {
    let now = friday().at;
    let said = |tried, reason: &str| {
        let task = Task {
            tried,
            reason: reason.to_owned(),
            retries: sample_retries(),
            state_since: now - Duration::from_secs(150),
            ..task(TaskState::Failed)
        };
        why_it_stopped(&task, now)
    };
    let fixed = said(Some(Tried::Fix), "checks failed");
    assert_eq!(fixed, "still fails after the fix, 2m ago · checks failed");
    let nothing = said(Some(Tried::NothingChanged), "the agent changed nothing");
    assert_eq!(nothing, "the agent changed nothing, 2m ago");
    assert_eq!(said(None, "checks failed"), "checks failed");

    with_language(Language::German, || {
        let fixed = said(
            Some(Tried::Fix),
            "checks failed: \"test\" exited with code 1",
        );
        assert_eq!(
            fixed,
            "trotz Korrektur nicht bestanden, vor 2 Min. · \
             Prüfungen fehlgeschlagen: \"test\" endete mit Code 1"
        );
    });
}

#[test]
fn what_a_person_wrote_is_not_translated_and_what_nook_says_is() {
    let now = friday().at;
    let reason = "checks failed: \"test\" exited with code 1";
    let said = "Prüfungen fehlgeschlagen: \"test\" endete mit Code 1";
    let failed = Task {
        reason: reason.to_owned(),
        previous_state: Some(TaskState::Verifying),
        ..task(TaskState::Failed)
    };
    let rejected = Task {
        previous_state: Some(TaskState::NeedsReview),
        ..failed.clone()
    };
    // Rejected, resumed, and then the conversation could not go on.
    let lost = Task {
        before_resume: Some(Box::new(BeforeResume {
            state: TaskState::Failed,
            reason: "too slow".to_owned(),
            previous_state: Some(TaskState::NeedsReview),
        })),
        ..failed.clone()
    };
    with_language(Language::German, || {
        assert_eq!(why_it_stopped(&failed, now), said);
        assert_eq!(why_it_stopped(&rejected, now), reason);
        assert_eq!(lost.rejection(), Some("too slow"));
        assert_eq!(why_it_stopped(&lost, now), said);
    });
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
    let long_ago = now.at - Duration::from_hours(24 * 5_000_000);
    assert_eq!(said(long_ago), "resume due");
}

#[test]
fn a_time_behind_a_verb_has_its_day_unless_that_is_today() {
    let now = friday();
    let after = |hours| at(now.at + Duration::from_hours(hours), now);
    assert_eq!(after(1), " at 09:00");
    assert_eq!(after(24), " Sat 08:00");
    assert_eq!(after(24 * 4_000_000), "");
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

#[test]
fn files_that_are_left_come_before_how_far_the_base_branch_is_behind() {
    let now = base(0, 3).on_github.unwrap().asked_at + Duration::from_mins(2);
    assert_eq!(about_base(&base(0, 0), now), None);
    let mut behind = base(0, 3);
    let said = about_base(&behind, now).unwrap();
    assert_eq!(said, "main is 3 commits behind GitHub, as of 2m ago");

    let file = LeftFile {
        path: "code".to_owned(),
        back: None,
    };
    behind.unfinished = Some(Unfinished {
        files: vec![file],
        copies: "/copies".to_owned(),
    });
    let said = about_base(&behind, now).unwrap();
    assert_eq!(said, "An update of main stopped halfway: 1 file needs you");
}
