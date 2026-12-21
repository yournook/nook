//! Printing text that nook did not write, and the words that its clients share.
//!
//! File names, branch names, and messages can come from an agent. A control
//! character in them could rewrite what the terminal shows, for example a Failed
//! as a Passed, so it is escaped. The same goes for the characters that change
//! the direction of the text after them.

use std::time::SystemTime;

use nook_core::status::TaskReport;

/// What a task says whose agent waits for the user.
pub const WAITS_FOR_YOU: &str = "waits for you";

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

/// How long what runs in `task` has printed nothing, such as `quiet 4m`, once that is
/// long enough to say so.
#[must_use]
pub fn quiet(task: &TaskReport, now: SystemTime) -> Option<String> {
    let quiet = task.quiet_for(now)?;
    Some(format!("quiet {}", age(now - quiet, now)))
}

/// `text` on one line.
#[must_use]
pub fn one_line(text: &str) -> String {
    escape(text.trim_end(), " ")
}

/// `text` with its line breaks.
#[must_use]
pub fn lines(text: &str) -> String {
    escape(text, "\n")
}

fn escape(text: &str, newline: &str) -> String {
    let mut escaped = String::new();
    for char in text.chars() {
        match char {
            '\n' => escaped.push_str(newline),
            char if char.is_control() || changes_direction(char) => {
                escaped.extend(char.escape_unicode());
            }
            char => escaped.push(char),
        }
    }
    escaped
}

fn changes_direction(char: char) -> bool {
    matches!(
        char,
        '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use nook_core::activity::Activity;
    use nook_core::status::TaskReport;
    use nook_core::task::{TaskId, TaskState};

    use super::{age, lines, one_line, quiet};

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
        let task = |last_output| TaskReport {
            id: TaskId::new(1).expect("the ID is valid"),
            branch: "nook/1".to_owned(),
            state: TaskState::Running,
            reason: String::new(),
            waiting_check: None,
            activity: Some(Activity {
                last_output,
                waits_for_user: false,
            }),
        };
        let after = |seconds| quiet(&task(Some(printed)), printed + Duration::from_secs(seconds));

        assert_eq!(after(59), None);
        assert_eq!(after(60).as_deref(), Some("quiet 1m"));
        assert_eq!(after(4 * 60 + 59).as_deref(), Some("quiet 4m"));
        assert_eq!(quiet(&task(None), printed + Duration::from_hours(1)), None);
    }

    #[test]
    fn text_cannot_control_the_terminal() {
        let text = "a\u{1b}[2Jb\u{202e}c\r\nd\n";
        assert_eq!(one_line(text), "a\\u{1b}[2Jb\\u{202e}c\\u{d} d");
        assert_eq!(lines(text), "a\\u{1b}[2Jb\\u{202e}c\\u{d}\nd\n");
    }

    #[test]
    fn other_text_stays_as_it_is() {
        assert_eq!(
            one_line("変更 e\u{301} 👩\u{200d}💻"),
            "変更 e\u{301} 👩\u{200d}💻"
        );
    }
}
