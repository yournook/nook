//! Telling a user who looks elsewhere that a task needs them.
//!
//! The terminal shows the notification and makes the sound, so that both also work over
//! SSH. `docs/platform-behavior.md` has what each terminal does with them, and why the
//! notification is an `OSC 9`.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::time::{Duration, Instant};

use nook_client::clock::Now;
use nook_core::config::Notify;
use nook_core::task::{Task, TaskId, TaskState};

use crate::card::{needs_you, reason, title};
use crate::clipboard::osc;
use crate::space::{Space, Spaces};
use crate::text::fit;

/// How long to wait for other tasks after the first one, to tell about all of them at
/// once. The time is fixed, so that a steady stream of tasks cannot hold it up.
const GATHER: Duration = Duration::from_secs(2);

/// The most columns of each part of a notification. Systems show only a few lines, and
/// terminals drop a sequence that is too long.
const LABEL: usize = 40;
const TITLE: usize = 80;
const REASON: usize = 160;

/// Gathers the tasks that begin to need the user, and makes what is sent to the
/// terminal about them.
#[derive(Debug, Default)]
pub(crate) struct Notifier {
    settings: Notify,
    in_tmux: bool,
    /// Whether the terminal has the focus, or `None` as long as it has not said so.
    pub(crate) has_focus: Option<bool>,
    /// The tasks to tell about, each with the number of its space.
    tasks: BTreeSet<(u64, TaskId)>,
    /// When to tell about them, once the loop has seen the first one.
    at: Option<Instant>,
}

impl Notifier {
    pub(crate) fn new(settings: Notify, in_tmux: bool) -> Self {
        Self {
            settings,
            in_tmux,
            ..Self::default()
        }
    }

    /// Takes in that `tasks` of the space `number` began to need the user.
    pub(crate) fn add(&mut self, number: u64, tasks: BTreeSet<TaskId>) {
        self.tasks.extend(tasks.into_iter().map(|id| (number, id)));
    }

    /// Takes in that the user looks at task `id` of the space `number`.
    pub(crate) fn forget(&mut self, number: u64, id: TaskId) {
        self.tasks.remove(&(number, id));
        if self.tasks.is_empty() {
            self.at = None;
        }
    }

    /// How long it is until something is due, if anything will be.
    pub(crate) fn time_left(&self, now: Instant) -> Option<Duration> {
        self.at.map(|at| at.saturating_duration_since(now))
    }

    /// What to send to the terminal now, if anything. Call it after everything that
    /// happened was taken in. A task that does not need the user anymore is left out.
    pub(crate) fn due(&mut self, spaces: &Spaces, now: Instant, clock: Now<'_>) -> Option<Vec<u8>> {
        if self.tasks.is_empty() || now < *self.at.get_or_insert(now + GATHER) {
            return None;
        }
        self.at = None;
        let tasks = std::mem::take(&mut self.tasks);
        let waiting: Vec<(&Space, &Task)> = tasks
            .into_iter()
            .filter_map(|(number, id)| {
                let space = spaces.iter().find(|space| space.number == number)?;
                let overview = space.live.task(id)?;
                (needs_you(overview)).then_some((space, overview))
            })
            .collect();
        let text = match waiting.as_slice() {
            [] => return None,
            [(space, overview)] => about(space, overview, clock),
            several => format!("nook: {} tasks need you", several.len()),
        };
        let mut bytes = Vec::new();
        if self.settings.desktop && self.has_focus != Some(true) {
            bytes.extend(osc(&format!("9;{text}"), self.in_tmux).into_bytes());
        }
        if self.settings.sound {
            bytes.push(b'\x07');
        }
        (!bytes.is_empty()).then_some(bytes)
    }
}

/// Whether the terminal is tmux, by the variables `TMUX` and `TERM`. Over SSH, only
/// `TERM` tells.
pub(crate) fn is_tmux(tmux: Option<&OsStr>, term: Option<&OsStr>) -> bool {
    tmux.is_some_and(|tmux| !tmux.is_empty())
        || term.is_some_and(|term| term.as_encoded_bytes().starts_with(b"tmux"))
}

/// The project, the task, and why it needs the user. It begins with a fixed word,
/// because a terminal can take an `OSC 9` that begins with a number for a command.
fn about(space: &Space, overview: &Task, clock: Now<'_>) -> String {
    let reason = reason(overview, clock);
    let (state, why) = match overview.state {
        TaskState::NeedsReview => ("needs review", Some(reason)),
        TaskState::Failed => ("failed", Some(reason)),
        TaskState::Error => ("stopped with an error", Some(reason)),
        // An agent that waits says no more than that.
        TaskState::Running => (reason.as_str(), None),
        _ => ("needs you", Some(reason)),
    };
    let mut text = format!(
        "nook: {} · task {} {state} · {}",
        clean(&space.label, LABEL),
        overview.id,
        clean(title(overview), TITLE),
    );
    if let Some(why) = why {
        text.push_str(" · ");
        text.push_str(&clean(&why, REASON));
    }
    text
}

/// `text` on one line of at most `columns` columns and without control characters, so
/// that it can neither end the sequence that it is put into nor begin another one.
fn clean(text: &str, columns: usize) -> String {
    let words = text.split(|char: char| char.is_control() || char.is_whitespace());
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    fit(&words.join(" "), columns)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::time::{Duration, Instant};

    use nook_core::activity::Activity;
    use nook_core::config::Notify;
    use nook_core::event::{Event, RecordedEvent, StateChanged};
    use nook_core::protocol::{Response, Snapshot, TaskActivity};
    use nook_core::pull_request::PullRequestState;
    use nook_core::task::{TaskId, TaskState};
    use ratatui::crossterm::event::Event as Input;

    use super::{GATHER, Notifier, is_tmux};
    use crate::app::{App, Update};
    use crate::fixtures::{self, *};
    use crate::theme::{Depth, Scheme, Theme};

    /// The numbers of the spaces of `api`, which is shown, and `web`.
    const API: u64 = 1;
    const WEB: u64 = 2;

    const ONE: &str = "\x1b]9;nook: web · task 1 failed · Task number 1 · changed\x1b\\\x07";

    /// `api` and `web`, each with the running tasks 1 to 3.
    fn app() -> App {
        let mut app = App::new(
            spaces(&["api", "web"]),
            Theme::new(Scheme::Plain, Depth::Exact),
        );
        snapshot(&mut app, API, TaskState::Running);
        snapshot(&mut app, WEB, TaskState::Running);
        app
    }

    fn snapshot(app: &mut App, number: u64, state: TaskState) {
        let tasks = (1..=3).map(|id| task(id, state, "started", 5)).collect();
        app.daemon(
            number,
            Update::Message(Response::Snapshot(Snapshot { seq: 1, tasks })),
        );
    }

    fn change(app: &mut App, number: u64, id: u64, change: StateChanged) {
        let recorded = RecordedEvent {
            seq: 2,
            task: TaskId::new(id).unwrap(),
            recorded_at: now(),
            event: Event::StateChanged(change),
        };
        app.daemon(number, Update::Message(Response::Event(Box::new(recorded))));
    }

    fn to(state: TaskState) -> StateChanged {
        StateChanged {
            from: TaskState::Verifying,
            to: state,
            reason: "changed".to_owned(),
            decision: None,
            retry: None,
            interrupted: false,
            resumes: false,
            or_anew: false,
            conversation_gone: false,
            agent_in_doubt: false,
            back_from: None,
            more_time: Vec::new(),
            usage_limit: None,
            unused: None,
            failure: None,
            auto_retry: false,
            rule: None,
            limit_step: None,
        }
    }

    /// Tells the app whether the agent of task 1 of the space `number` waits.
    fn waits(app: &mut App, number: u64, waits_for_user: bool) {
        let message = Response::Activity(TaskActivity {
            task: TaskId::new(1).unwrap(),
            activity: Activity {
                last_output: Some(now()),
                last_operation: None,
                waits_for_user,
            },
        });
        app.daemon(number, Update::Message(message));
    }

    #[test]
    fn an_agent_that_begins_to_wait_is_told_once_each_time() {
        let text = "\x1b]9;nook: web · task 1 waits for you · Task number 1\x1b\\\x07";
        let mut app = app();
        for _ in 0..2 {
            waits(&mut app, WEB, false);
            assert_eq!(sent(&mut app), "");
            waits(&mut app, WEB, true);
            waits(&mut app, WEB, true);
            assert_eq!(sent(&mut app), text);
            waits(&mut app, WEB, true);
            assert_eq!(sent(&mut app), "");
        }
        waits(&mut app, WEB, false);
        waits(&mut app, WEB, true);
        waits(&mut app, WEB, false);
        assert_eq!(sent(&mut app), "", "it works again");
    }

    #[test]
    fn an_agent_that_waits_is_not_told_while_its_conversation_is_on_the_screen() {
        let id = |id| TaskId::new(id).unwrap();
        for (open, is_told) in [(1, false), (2, true)] {
            let mut app = app();
            app.open_talk(id(open));
            waits(&mut app, API, true);
            assert_eq!(!sent(&mut app).is_empty(), is_told, "{open}");
            // The same number in another project is another task.
            waits(&mut app, WEB, true);
            assert!(!sent(&mut app).is_empty(), "{open}");
        }

        let mut app = app();
        waits(&mut app, API, true);
        assert_eq!(
            app.notifier.due(&app.spaces, Instant::now(), here()),
            None,
            "it gathers"
        );
        app.open_talk(id(1));
        assert_eq!(app.notifier.time_left(Instant::now()), None);
        assert_eq!(sent(&mut app), "");

        waits(&mut app, API, false);
        app.leave_talk();
        waits(&mut app, API, true);
        assert!(!sent(&mut app).is_empty(), "the user left it");
    }

    #[test]
    fn opening_a_conversation_keeps_what_is_told_about_other_tasks() {
        let mut app = app();
        change(&mut app, WEB, 1, to(TaskState::Failed));
        waits(&mut app, API, true);
        let start = Instant::now();
        assert_eq!(app.notifier.due(&app.spaces, start, here()), None);
        app.open_talk(TaskId::new(1).unwrap());
        assert_eq!(app.notifier.time_left(start), Some(GATHER));
        assert_eq!(sent(&mut app), ONE);
    }

    /// Everything that is sent from now on, until well after the tasks were gathered.
    fn sent(app: &mut App) -> String {
        let start = Instant::now();
        let mut sent = Vec::new();
        for after in [Duration::ZERO, GATHER, GATHER * 2, GATHER * 3] {
            let bytes = app.notifier.due(&app.spaces, start + after, here());
            sent.extend(bytes.into_iter().flatten());
        }
        String::from_utf8(sent).unwrap()
    }

    #[test]
    fn a_task_that_begins_to_need_the_user_is_told_once_with_its_project_and_reason() {
        for (state, words) in [
            (TaskState::NeedsReview, "needs review"),
            (TaskState::Failed, "failed"),
            (TaskState::Error, "stopped with an error"),
        ] {
            let mut app = app();
            change(&mut app, WEB, 1, to(state));
            assert_eq!(sent(&mut app), ONE.replace("failed", words));
            assert_eq!(sent(&mut app), "");
        }
        let mut app = app();
        change(&mut app, WEB, 1, to(TaskState::Running));
        change(&mut app, WEB, 1, to(TaskState::Passed));
        assert_eq!(sent(&mut app), "");
    }

    #[test]
    fn a_pull_request_that_begins_to_need_the_user_is_told() {
        let mut app = fixtures::app(Scheme::Plain, vec![with_status(1, github(), 5)]);
        observe(&mut app, 1, github());
        assert_eq!(sent(&mut app), "");
        observe(&mut app, 1, mika_asks_for_changes());
        let sent = sent(&mut app);
        assert!(sent.contains(" · task 1 needs you · "), "{sent}");
        assert!(sent.ends_with(" changes requested\x1b\\\x07"), "{sent}");
    }

    #[test]
    fn the_first_task_starts_a_fixed_wait_and_all_that_come_within_it_are_one_number() {
        let mut app = app();
        let start = Instant::now();
        assert_eq!(app.notifier.time_left(start), None);
        change(&mut app, API, 1, to(TaskState::Failed));
        assert_eq!(app.notifier.due(&app.spaces, start, here()), None);
        assert_eq!(app.notifier.time_left(start), Some(GATHER));

        let later = start + GATHER.saturating_sub(Duration::from_millis(1));
        change(&mut app, WEB, 1, to(TaskState::Error));
        change(&mut app, WEB, 2, to(TaskState::NeedsReview));
        assert_eq!(app.notifier.due(&app.spaces, later, here()), None);
        let bytes = app.notifier.due(&app.spaces, start + GATHER, here());

        let text = "\x1b]9;nook: 3 tasks need you\x1b\\\x07";
        assert_eq!(bytes.as_deref(), Some(text.as_bytes()));
        assert_eq!(app.notifier.time_left(start), None);
        assert_eq!(sent(&mut app), "");
    }

    #[test]
    fn a_task_that_needs_nobody_anymore_or_whose_project_is_gone_is_left_out() {
        let mut app = app();
        change(&mut app, API, 1, to(TaskState::Failed));
        change(&mut app, API, 1, to(TaskState::Verifying));
        change(&mut app, WEB, 1, to(TaskState::Failed));
        assert_eq!(sent(&mut app), ONE);

        change(&mut app, WEB, 2, to(TaskState::Failed));
        app.spaces.remove(&"web".parse().unwrap());
        assert_eq!(sent(&mut app), "");
    }

    #[test]
    fn what_the_user_did_and_what_a_snapshot_shows_is_not_told() {
        let mut app = app();
        let interrupted = StateChanged {
            interrupted: true,
            ..to(TaskState::Error)
        };
        change(&mut app, WEB, 1, interrupted);
        snapshot(&mut app, API, TaskState::Failed);
        assert_eq!(sent(&mut app), "");
    }

    #[test]
    fn a_fix_that_changed_nothing_is_told_and_the_end_of_a_conversation_is_not() {
        for interactive in [false, true] {
            let mut app = app();
            let status = in_state(github(), PullRequestState::Closed);
            let mut running = with_status(1, status, 5);
            running.state = TaskState::Running;
            running.interactive = interactive;
            let space = app.spaces.by_number_mut(WEB).unwrap();
            space.apply(Response::Snapshot(Snapshot {
                seq: 1,
                tasks: vec![running],
            }));
            let back = StateChanged {
                from: TaskState::Running,
                ..to(TaskState::Passed)
            };
            change(&mut app, WEB, 1, back);
            assert_eq!(sent(&mut app).is_empty(), interactive);
        }
    }

    #[test]
    fn while_the_terminal_has_the_focus_there_is_only_the_sound() {
        let mut app = app();
        let mut fail = |event: Option<Input>| {
            if let Some(event) = event {
                app.event(event);
            }
            change(&mut app, WEB, 1, to(TaskState::Verifying));
            change(&mut app, WEB, 1, to(TaskState::Failed));
            sent(&mut app)
        };
        assert_eq!(fail(None), ONE, "never reported");
        assert_eq!(fail(Some(Input::FocusGained)), "\x07");
        assert_eq!(fail(None), "\x07", "it still has it");
        assert_eq!(fail(Some(Input::FocusLost)), ONE);
    }

    #[test]
    fn each_of_the_two_can_be_turned_off() {
        let only_text = ONE.trim_end_matches('\x07');
        for (desktop, sound, expected) in [
            (true, true, ONE),
            (true, false, only_text),
            (false, true, "\x07"),
            (false, false, ""),
        ] {
            let mut app = app();
            app.notifier = Notifier::new(Notify { desktop, sound }, false);
            change(&mut app, WEB, 1, to(TaskState::Failed));
            assert_eq!(sent(&mut app), expected);
        }
    }

    #[test]
    fn no_text_can_end_the_sequence_or_begin_another_one() {
        let evil = "a\x1b\\b\x07c\u{9c}d\x1b]9;e\u{9d}f\r\ng 検索";
        let mut app = app();
        app.spaces.by_number_mut(WEB).unwrap().label = evil.to_owned();
        let mut overview = task(1, TaskState::Running, "started", 5);
        overview.prompt = Some(evil.replace("\r\n", " "));
        app.daemon(
            WEB,
            Update::Message(Response::Snapshot(Snapshot {
                seq: 1,
                tasks: vec![overview],
            })),
        );
        let failed = StateChanged {
            reason: evil.to_owned(),
            ..to(TaskState::Failed)
        };
        change(&mut app, WEB, 1, failed);

        let clean = "a \\b c d ]9;e f g 検索";
        assert_eq!(
            sent(&mut app),
            format!("\x1b]9;nook: {clean} · task 1 failed · {clean} · {clean}\x1b\\\x07")
        );
    }

    #[test]
    fn a_long_reason_is_cut() {
        let mut app = app();
        let failed = StateChanged {
            reason: "long ".repeat(1000),
            ..to(TaskState::Failed)
        };
        change(&mut app, WEB, 1, failed);
        let sent = sent(&mut app);
        assert!(sent.ends_with("…\x1b\\\x07"), "{sent}");
        assert!(sent.len() < 400, "{sent}");
    }

    #[test]
    fn in_tmux_the_notification_is_wrapped_and_the_bell_is_not() {
        let mut app = app();
        app.notifier = Notifier::new(Notify::default(), true);
        change(&mut app, WEB, 1, to(TaskState::Failed));
        assert_eq!(
            sent(&mut app),
            "\x1bPtmux;\x1b\x1b]9;nook: web · task 1 failed · Task number 1 · changed\
             \x1b\x1b\\\x1b\\\x07"
        );

        let is_tmux =
            |tmux: Option<&str>, term: &str| is_tmux(tmux.map(OsStr::new), Some(OsStr::new(term)));
        assert!(is_tmux(
            Some("/tmp/tmux-501/default,1,0"),
            "screen-256color"
        ));
        assert!(is_tmux(None, "tmux-256color"), "over SSH");
        assert!(!is_tmux(None, "xterm-256color"));
        assert!(!is_tmux(Some(""), "xterm-ghostty"));
    }
}
