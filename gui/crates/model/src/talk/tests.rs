use std::num::NonZeroU16;
use std::sync::mpsc::{Receiver, channel};

use nook_protocol::lead::LeadOf;
use nook_protocol::open_terminal::{Opened, agent_works_too};
use nook_protocol::protocol::{ErrorCode, Request, Response, SessionInput, SessionOutput};
use nook_protocol::task::TaskState;
use nook_protocol::task::samples::task;

use super::*;
use crate::card::TimeZone;
use crate::machine::tests::{Fake, Followed, first, wait_for};
use crate::terminal::look::tests::LIGHT;

/// Only a test that fails waits so long.
/// For all that one waits for together.
const PATIENCE: Duration = Duration::from_secs(20);

fn size(rows: u16, cols: u16) -> TerminalSize {
    let (rows, cols) = (NonZeroU16::new(rows), NonZeroU16::new(cols));
    TerminalSize {
        rows: rows.unwrap(),
        cols: cols.unwrap(),
    }
}

fn talking() -> Task {
    let mut task = task(TaskState::Running);
    task.interactive = true;
    task
}

fn output(text: &str) -> Response {
    let bytes = text.as_bytes().to_vec();
    Response::SessionOutput(SessionOutput { bytes })
}

/// Of this device.
#[derive(Clone, Default)]
struct Kept(Arc<Mutex<Vec<String>>>);

impl Kept {
    fn with(texts: &[&str]) -> Self {
        Self(Arc::new(Mutex::new(
            texts.iter().map(|&it| it.into()).collect(),
        )))
    }
}

impl Texts for Kept {
    fn all(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }

    fn sent(&self, text: &str) {
        self.0.lock().unwrap().push(text.to_owned());
    }

    fn arrived(&self, text: &str) {
        let mut all = self.0.lock().unwrap();
        let at = all.iter().position(|it| it == text);
        all.remove(at.expect("it was sent"));
    }
}

const CONTROL: Modifiers = Modifiers {
    control: true,
    alt: false,
    shift: false,
    platform: false,
};

/// An app that looks each time that something has changed, as an app does.
struct App {
    fake: Arc<Fake>,
    talk: Talk,
    kept: Kept,
    changed: Receiver<()>,
    viewed: std::cell::RefCell<Viewed>,
    /// The rows of the last pictures, by their number.
    rows: std::cell::RefCell<std::collections::BTreeMap<usize, String>>,
}

impl App {
    fn new(fake: Arc<Fake>, whom: Whom, kept: Kept) -> Self {
        let followed = Followed::new(&fake);
        followed.with_tasks();
        let (tell, changed) = channel();
        let talk = Talk::open(
            Arc::clone(&followed.machine),
            whom,
            kept.clone(),
            move || {
                // Nobody listens at the end of a test.
                let _ = tell.send(());
            },
        );
        talk.set_room(size(5, 40));
        Self {
            fake,
            talk,
            kept,
            changed,
            viewed: std::cell::RefCell::default(),
            rows: std::cell::RefCell::default(),
        }
    }

    /// In a conversation that can be typed in.
    fn open() -> Self {
        let fake = Fake::new(vec![talking()]);
        let app = Self::new(fake, Whom::Task(first()), Kept::default());
        app.until(|stand| stand.can_type);
        app
    }

    fn look(&self) {
        let mut viewed = self.viewed.borrow_mut();
        let Some(picture) = self.talk.picture(&mut viewed, None, 5, &LIGHT) else {
            return;
        };
        let mut rows = self.rows.borrow_mut();
        rows.retain(|row, _| (picture.first..picture.first + 5).contains(row));
        for (number, row) in picture.news {
            let texts: String = row.into_iter().map(|run| run.text).collect();
            rows.insert(number, texts.trim_end().to_owned());
        }
    }

    fn until(&self, is_so: impl Fn(&Stand) -> bool) -> Stand {
        let deadline = Instant::now() + PATIENCE;
        loop {
            self.look();
            let stand = self.talk.stand();
            if is_so(&stand) {
                return stand;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            let heard = self.changed.recv_timeout(left);
            heard.unwrap_or_else(|_| panic!("it does not come: {stand:?}"));
        }
    }

    fn until_shown(&self, text: &str) {
        self.until(|_| self.rows.borrow().values().any(|row| row.contains(text)));
    }

    /// Everything but the sizes, in the conversation with that number.
    fn inputs(&self, talk: usize) -> String {
        inputs(&self.fake, talk)
    }
}

/// With the enter that the daemon types after a text.
fn inputs(fake: &Fake, talk: usize) -> String {
    let all = fake.typed().remove(talk).into_iter();
    let bytes = all.filter_map(|typed| match typed {
        SessionInput::Input { bytes } => Some(bytes),
        SessionInput::Submit { mut bytes } => {
            bytes.push(b'\r');
            Some(bytes)
        }
        SessionInput::Resize(_) => None,
    });
    String::from_utf8(bytes.flatten().collect()).unwrap()
}

#[test]
fn what_the_agent_prints_is_shown_and_what_is_typed_gets_there() {
    let app = App::open();
    app.fake.say(&output("Which one?\r\n1. Yes"));
    app.until_shown("1. Yes");

    assert!(app.talk.send_key("1", Modifiers::default()));
    assert!(app.talk.send_text("直して\nはやく"));
    // Nothing goes with ctrl but a letter.
    for name in ["1", "3", "escape", "あ"] {
        assert!(!app.talk.send_key(name, CONTROL));
    }
    assert!(app.talk.send_key("c", CONTROL));
    wait_for(|| app.inputs(0) == "1直して\rはやく\r\x03");
    assert_eq!(app.until(|_| true).unsure, []);
    wait_for(|| app.kept.all().is_empty());
}

#[test]
fn what_is_typed_straight_into_the_terminal_goes_as_it_is_and_is_not_kept() {
    let app = App::open();
    app.fake.be_stuck(true);
    let up = Direct::Key("up", CONTROL);
    for typed in [Direct::Text("s3cret"), up, Direct::Paste("a\nb")] {
        assert_eq!(app.talk.type_in(typed), Some(true));
    }
    assert_eq!(
        app.talk.type_in(Direct::Key("a", Modifiers::default())),
        None
    );
    wait_for(|| app.inputs(0) == "s3cret\x1b[1;5Aa\rb");

    app.fake.cut();
    let stand = app.until(|stand| !stand.can_type);
    assert_eq!(stand.unsure, [], "it can be a password");
    assert_eq!(app.kept.all(), [""; 0]);
    assert_eq!(app.talk.type_in(Direct::Text("x")), Some(false));
}

#[test]
fn nothing_is_typed_before_the_picture_is_the_one_of_now() {
    let app = App::open();
    app.fake.say(&output("Delete it?"));
    app.until_shown("Delete it?");
    app.fake.hold_back();
    app.fake.cut();
    let stand = app.until(|stand| stand.says == Some("Catching up"));
    assert!(!stand.can_type);

    app.fake.say(&output("Delete it?\r\nDelete all?"));
    wait_for(|| app.talk.shared.state().terminal.cursor().unwrap().at.row == 1);
    assert!(!app.talk.send_key("1", Modifiers::default()));
    assert!(!app.talk.send_text("yes"));
    app.look();
    assert_eq!(app.rows.borrow()[&1], "");

    app.fake.say(&Response::SessionCaughtUp);
    app.until(|stand| stand.can_type && stand.says.is_none());
    app.until_shown("Delete all?");
    assert_eq!(app.inputs(1), "");
}

#[test]
fn what_may_not_have_arrived_is_said_and_not_sent_again() {
    let app = App::open();
    app.fake.be_stuck(true);
    assert!(app.talk.send_text("merge it"));
    wait_for(|| app.inputs(0) == "merge it\r");

    app.fake.cut();
    let stand = app.until(|stand| !stand.unsure.is_empty());
    assert_eq!(stand.unsure, [Typed::Text("merge it".to_owned())]);
    assert_eq!(app.kept.all(), ["merge it"]);

    app.fake.be_stuck(false);
    let stand = app.until(|stand| stand.can_type);
    assert_eq!(stand.unsure.len(), 1);
    assert!(app.talk.send_key("escape", Modifiers::default()));
    wait_for(|| !app.inputs(1).is_empty());
    assert_eq!(app.inputs(1), "\x1b");
    app.talk.forget_unsure();
    assert_eq!(app.until(|_| true).unsure, []);
    assert_eq!(app.kept.all(), [""; 0]);
}

#[test]
fn what_had_not_arrived_when_the_page_closed_is_said_at_the_next_opening() {
    let App {
        fake, talk, kept, ..
    } = App::open();
    fake.be_stuck(true);
    assert!(talk.send_text("merge it"));
    assert_eq!(kept.all(), ["merge it"]);
    let shared = Arc::clone(&talk.shared);
    drop(talk);
    wait_for(|| inputs(&fake, 0) == "merge it\r");
    assert!(!shared.state().is_closed);

    let again = App::new(fake, Whom::Task(first()), kept);
    let stand = again.until(|stand| stand.can_type);
    assert_eq!(stand.unsure, [Typed::Text("merge it".to_owned())]);
    assert_eq!(again.inputs(1), "");
}

#[test]
fn a_page_that_closes_lets_what_was_typed_arrive_first() {
    let App {
        fake, talk, kept, ..
    } = App::open();
    fake.be_stuck(true);
    assert!(talk.send_text("go on"));
    let shared = Arc::clone(&talk.shared);
    drop(talk);
    fake.be_stuck(false);
    wait_for(|| shared.state().is_closed);
    assert_eq!(kept.all(), [""; 0]);
}

#[test]
fn what_arrived_just_before_the_agent_ended_is_unsure() {
    let app = App::open();
    for text in ["long ago", "one more thing", "/exit"] {
        assert!(app.talk.send_text(text));
    }
    wait_for(|| app.talk.shared.state().arrived.len() == 3);
    app.talk.shared.state().arrived[0].1 -= LAST_MOMENT;
    app.fake.say(&Response::SessionEnded);
    let stand = app.until(|stand| stand.phase == Phase::Ended);
    assert_eq!(stand.unsure, [Typed::Text("one more thing".to_owned())]);
    assert_eq!(app.kept.all(), ["one more thing"]);
}

#[test]
fn a_lost_way_is_tried_again_after_longer_and_longer_pauses() {
    let now = Instant::now();
    let mut state = State::new(Box::new(Kept::default()), now);
    let mut pause = || {
        state.lose("no route".to_owned(), now);
        state.try_at - now
    };
    assert_eq!(pause(), AGAIN_AFTER);
    assert_eq!(pause(), AGAIN_AFTER * 2);
    assert_eq!(pause(), AGAIN_AFTER * 4);
    assert_eq!((0..20).map(|_| pause()).last(), Some(LONGEST_PAUSE));
    state.hear(Shown::CaughtUp, now);
    state.lose("no route".to_owned(), now);
    assert_eq!(state.try_at - now, AGAIN_AFTER);
}

#[test]
fn a_refusal_ends_it_and_is_not_tried_again() {
    let fake = Fake::new(vec![talking()]);
    fake.answer(Response::error(ErrorCode::RequestFailed, "nobody is there"));
    let app = App::new(fake, Whom::Task(first()), Kept::with(&["yes"]));
    let stand = app.until(|stand| stand.phase == Phase::Ended);
    assert_eq!(stand.why.as_deref(), Some("Nobody is there"));
    assert!(stand.can_start_again);
    assert_eq!(stand.unsure, [Typed::Text("yes".to_owned())]);
    assert!(!app.talk.shared.state().may_connect());
}

#[test]
fn without_a_way_nothing_is_taken_and_the_screen_stays_until_all_of_it_is_back() {
    let app = App::open();
    app.fake.say(&output("one\r\ntwo"));
    app.until_shown("two");
    app.fake.be_unreachable(Some("no route to host"));
    app.fake.cut();

    let stand = app.until(|stand| stand.why.is_some());
    assert!(!stand.can_type);
    assert_eq!(stand.says, Some("No way to the agent, trying again"));
    app.until(|stand| stand.why.as_deref() == Some("No route to host"));
    // Once the computer is gone too, it says so as everywhere.
    app.fake.hang_up();
    let why = "No connection, trying again: no route to host.";
    // The app hears of that from the computer, and not from the conversation.
    wait_for(|| app.talk.stand().why.as_deref() == Some(why));
    assert!(!app.talk.send_text("hello"));
    assert_eq!(stand.unsure, []);
    app.until_shown("two");

    app.fake.be_unreachable(None);
    app.until(|stand| stand.can_type);
    app.fake.say(&output("one\r\ntwo\r\nthree"));
    app.until_shown("three");
    let rows: Vec<_> = app.rows.borrow().values().cloned().collect();
    assert_eq!(rows, ["one", "two", "three", "", ""]);
    // It asks again after the first refusal only if the computer is back.
    assert_eq!(app.fake.typed()[1], []);
}

#[test]
fn an_app_in_the_background_leaves_and_comes_back_to_the_same_conversation() {
    let app = App::open();
    assert!(app.talk.send_text("go on"));
    app.talk.leave();
    // What was typed before still gets there.
    wait_for(|| app.inputs(0) == "go on\r");
    assert!(!app.talk.send_text("more"));
    let stand = app.until(|stand| stand.says.is_some());
    assert_eq!(stand.says, Some("Connecting"));
    assert_eq!(app.fake.typed().len(), 1);

    app.talk.come_back();
    let stand = app.until(|stand| stand.can_type);
    assert_eq!(stand.unsure, []);
    assert_eq!(app.fake.typed().len(), 2);
}

#[test]
fn only_the_last_of_many_sizes_is_sent() {
    let app = App::open();
    for rows in 6..30 {
        app.talk.set_room(size(rows, 40));
    }
    let resize = SessionInput::Resize(size(29, 40));
    wait_for(|| app.fake.typed()[0].last() == Some(&resize));
    app.talk.set_room(size(5, 90));
    let turned = SessionInput::Resize(size(5, 90));
    wait_for(|| app.fake.typed()[0].last() == Some(&turned));
    assert!(app.fake.typed()[0].len() < 20);
}

#[test]
fn a_conversation_that_has_ended_takes_nothing_and_says_so() {
    let app = App::open();
    app.fake.say(&output("bye"));
    app.fake.say(&Response::SessionEnded);
    let stand = app.until(|stand| stand.phase == Phase::Ended);
    assert_eq!(stand.says, Some("The conversation has ended"));
    assert!(!stand.can_type && !stand.can_start_again && !stand.can_clear);
    assert!(!app.talk.send_text("hello"));
    // What it printed last stays.
    app.until_shown("bye");
    // Until its changes are committed, the state is that. Then the task waits for a review.
    assert!(stand.is_told_by(&talking()));
    assert!(!stand.is_told_by(&task(TaskState::NeedsReview)));
}

#[test]
fn a_task_that_talks_no_more_when_the_way_is_back_has_ended() {
    let app = App::open();
    app.fake.go_on_with(vec![task(TaskState::NeedsReview)]);
    let refusal = Response::error(ErrorCode::RequestFailed, "nobody talks there");
    app.fake.answer(refusal);
    app.fake.hang_up();
    app.until(|stand| stand.phase == Phase::Ended);
    assert_eq!(app.fake.typed().len(), 1);
}

#[test]
fn a_lead_is_started_first_and_can_be_cleared_and_started_again() {
    let of = LeadOf::Project("app".parse().unwrap());
    let key = LeadKey {
        machine: crate::MachineId::this_computer(),
        of: of.clone(),
    };
    let fake = Fake::new(Vec::new());
    fake.answer_in_turn([Response::LeadStarted {
        projects: vec!["app".parse().unwrap()],
    }]);
    let followed = Followed::new(&fake);
    followed.with_tasks();
    let talk = Talk::open(
        Arc::clone(&followed.machine),
        Whom::Lead(key),
        Kept::default(),
        || {},
    );
    assert!(!talk.stand().can_clear);
    talk.set_room(size(5, 40));
    wait_for(|| talk.stand().can_type);

    let stand = talk.stand();
    assert!(stand.can_clear && stand.name == "The app" && stand.says.is_none());
    let asked = fake.requests();
    assert!(matches!(asked[0], Request::StartLead { .. }), "{asked:?}");
    assert!(matches!(asked[1], Request::AttachLead { .. }), "{asked:?}");

    fake.say(&Response::SessionEnded);
    wait_for(|| talk.stand().can_start_again);
    fake.answer_in_turn([Response::error(ErrorCode::RequestFailed, "no agent")]);
    talk.start_again();
    wait_for(|| talk.stand().why.is_some());
    let stand = talk.stand();
    assert_eq!(
        (stand.phase, stand.why.as_deref()),
        (Phase::Ended, Some("No agent"))
    );
    assert!(stand.can_start_again);
}

#[test]
fn a_lead_that_ended_while_the_app_was_away_can_be_started_again() {
    let key = LeadKey {
        machine: crate::MachineId::this_computer(),
        of: LeadOf::Project("app".parse().unwrap()),
    };
    let fake = Fake::new(Vec::new());
    fake.answer_in_turn([Response::LeadStarted {
        projects: Vec::new(),
    }]);
    let app = App::new(fake, Whom::Lead(key), Kept::default());
    app.until(|stand| stand.can_type);
    app.talk.leave();
    app.until(|stand| stand.says.is_some());

    let refusal = Response::error(ErrorCode::RequestFailed, "this lead does not run");
    app.fake.answer(refusal);
    app.talk.come_back();
    let stand = app.until(|stand| stand.phase == Phase::Ended);
    assert!(stand.can_start_again && stand.why.is_none());
}

fn opened() -> Response {
    Response::TerminalOpened(Opened {
        was_open: false,
        agent_works: true,
    })
}

#[test]
fn a_terminal_is_opened_first_and_is_not_opened_again_after_its_end() {
    let fake = Fake::new(vec![talking()]);
    fake.answer_in_turn([opened()]);
    let app = App::new(fake, Whom::Terminal(first().terminal()), Kept::default());
    assert!(!app.talk.stand().can_clear);
    let stand = app.until(|stand| stand.can_type);
    assert!(stand.can_clear && stand.name == "The app" && stand.says.is_none());
    assert_eq!(stand.note.as_deref(), Some(agent_works_too()));
    let asked = app.fake.requests();
    assert!(
        matches!(asked[0], Request::OpenTerminal { .. }),
        "{asked:?}"
    );
    assert!(
        matches!(asked[1], Request::AttachTerminal { .. }),
        "{asked:?}"
    );

    // Somebody typed `exit` while the app was away.
    app.talk.leave();
    app.until(|stand| !stand.can_type);
    let refusal = Response::error(ErrorCode::RequestFailed, "this terminal is not open");
    app.fake.answer(refusal);
    app.talk.come_back();
    let stand = app.until(|stand| stand.phase == Phase::Ended);
    assert_eq!(stand.says, Some("The terminal is closed"));
    assert!(stand.why.is_none() && stand.note.is_none());
    assert!(!stand.can_clear && !stand.can_start_again);
    let asked = app.fake.requests();
    let opens = { asked.iter() }.filter(|it| matches!(it, Request::OpenTerminal { .. }));
    assert_eq!(opens.count(), 1, "{asked:?}");
}

#[test]
fn a_terminal_that_cannot_open_says_why_and_can_be_tried_again() {
    let fake = Fake::new(Vec::new());
    let why = "no terminal was opened: no shell";
    fake.answer(Response::error(ErrorCode::RequestFailed, why));
    let key = first().of_project().terminal();
    let app = App::new(fake, Whom::Terminal(key), Kept::default());
    let stand = app.until(|stand| stand.phase == Phase::Ended);
    assert_eq!(
        stand.why.as_deref(),
        Some("No terminal was opened: no shell")
    );
    assert!(stand.can_start_again && !stand.can_clear);
}

#[test]
fn a_terminal_is_closed_for_good() {
    let fake = Fake::new(Vec::new());
    fake.answer_in_turn([opened()]);
    let key = first().of_project().terminal();
    let app = App::new(fake, Whom::Terminal(key.clone()), Kept::default());
    app.until(|stand| stand.can_type);
    app.fake.answer(Response::TerminalClosed { was_open: true });
    app.talk.clear().unwrap();
    let asked = app.fake.requests();
    let close = Request::CloseTerminal { of: key.of };
    assert_eq!(asked.last(), Some(&close));
}

#[test]
fn an_agent_that_prints_without_an_end_waits_for_the_app() {
    let app = App::open();
    app.look();
    let part = output(&"x".repeat(32 * 1024));
    thread::scope(|scope| {
        scope.spawn(|| {
            for _ in 0..40 {
                app.fake.say(&part);
            }
            app.fake.say(&output("\r\nthe end"));
        });
        wait_for(|| app.talk.shared.state().unseen >= MOST_UNSEEN);
        let unseen = app.talk.shared.state().unseen;
        assert!(unseen < MOST_UNSEEN + 64 * 1024, "{unseen}");
        app.until_shown("the end");
    });
}

#[test]
fn a_conversation_that_cannot_be_ended_goes_on() {
    let app = App::open();
    app.fake
        .answer(Response::error(ErrorCode::RequestFailed, "not now"));
    assert!(app.talk.finish().is_err());
    assert_eq!(app.talk.stand().phase, Phase::Open);

    app.fake.answer(Response::FinishRequested);
    assert!(app.talk.finish().is_ok());
    let stand = app.talk.stand();
    assert!(stand.phase == Phase::Finishing && !stand.can_type);
}

#[test]
fn what_is_decided_is_about_this_conversation_only() {
    let (mut decided, key) = (Decided::default(), first());
    let now = Now {
        at: SystemTime::UNIX_EPOCH,
        zone: &TimeZone::UTC,
    };
    let mut task = talking();
    let name = |decided: &Decided, task: &Task, phase| {
        status(task, phase, decided.has(&key, task), String::new(), now).name
    };
    assert_eq!(name(&decided, &task, Phase::Open), "Undecided");
    decided.set(&key, &task, true);
    assert_eq!(name(&decided, &task, Phase::Open), "Decided");
    assert_eq!(name(&decided, &task, Phase::Ended), "The session ends");
    task.state_since += Duration::from_secs(1);
    assert_eq!(name(&decided, &task, Phase::Open), "Undecided");
    task.state = TaskState::NeedsReview;
    assert!(!decided.has(&key, &task));
}
