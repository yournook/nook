use std::time::{Duration, Instant, SystemTime};

use nook_protocol::activity::Activity;
use nook_protocol::protocol::{Response, TaskActivity};
use nook_protocol::task::TaskId;
use ratatui::crossterm::event::{Event, KeyCode};

use super::Pace;
use crate::Message;
use crate::app;
use crate::session::{Update, What};

const AT_ONCE: Duration = Duration::ZERO;

fn output() -> Message {
    let what = What::Lost("it is gone".to_owned());
    Message::Session(Update { number: 1, what })
}

/// What the daemon tells of a task that printed something.
fn printed() -> Message {
    let activity = Activity {
        last_output: Some(SystemTime::UNIX_EPOCH),
        last_operation: None,
        waits_for_user: false,
    };
    let task = TaskId::new(1).unwrap();
    let told = Response::Activity(TaskActivity { task, activity });
    Message::Daemon(1, app::Update::Message(told))
}

fn millis(count: u64) -> Duration {
    Duration::from_millis(count)
}

#[test]
fn output_that_follows_output_waits_until_16_ms_are_over_and_is_then_drawn_without_a_message() {
    let start = Instant::now();
    let mut pace = Pace::new(start);
    assert_eq!(pace.hold(&[output()], start), AT_ONCE);
    pace.drawn(start);
    assert_eq!(pace.hold(&[output()], start + millis(1)), millis(15));
    // More of it does not make it later.
    assert_eq!(
        pace.hold(&[output(), printed()], start + millis(10)),
        millis(6)
    );
    // Something else is due, such as the next mark of what runs.
    assert_eq!(pace.hold(&[], start + millis(12)), AT_ONCE);
    assert_eq!(pace.hold(&[], start + millis(16)), AT_ONCE);
    pace.drawn(start + millis(16));
    assert_eq!(pace.hold(&[output()], start + millis(17)), millis(15));
    assert_eq!(pace.hold(&[output()], start + millis(32)), AT_ONCE);
}

#[test]
fn a_key_is_drawn_at_once_also_between_output_and_so_is_what_the_agent_shows_for_it() {
    let start = Instant::now();
    let key = || Message::Terminal(Event::Key(KeyCode::Char('a').into()));
    let mut pace = Pace::new(start);
    assert_eq!(pace.hold(&[output()], start), AT_ONCE);
    pace.drawn(start);
    assert_eq!(pace.hold(&[output()], start + millis(1)), millis(15));
    let mixed = [output(), key(), output()];
    assert_eq!(pace.hold(&mixed, start + millis(2)), AT_ONCE);
    pace.drawn(start + millis(2));
    assert_eq!(pace.hold(&[output()], start + millis(3)), AT_ONCE);
    pace.drawn(start + millis(3));
    assert_eq!(pace.hold(&[output()], start + millis(4)), millis(15));
}
