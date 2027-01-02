use std::num::NonZeroU16;
use std::sync::mpsc::{Receiver, channel};

use nook_protocol::chat::{
    AnswerOutcome, Asked, ChatNow, Entry, EntryKind, Question, Reply, TextOutcome, Turn,
};
use nook_protocol::lead::LeadOf;
use nook_protocol::operation::Operation;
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
fn a_text_that_the_agent_did_not_read_is_unsure() {
    let app = App::open();
    app.fake.be_stuck(true);
    assert!(app.talk.send_text("yes"));
    assert!(app.talk.send_key("escape", Modifiers::default()));
    assert!(app.talk.send_text("go on"));
    for is_entered in [false, true] {
        app.fake.say(&Response::SessionSubmitted { is_entered });
    }
    let yes = [Typed::Text("yes".to_owned())];
    app.until(|stand| stand.unsure == yes && app.kept.all() == ["yes"]);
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
    state.hear(Shown::CaughtUp, &SessionPlace::default(), now);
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

fn place(at: u64) -> SessionPlace {
    let recording = "r".to_owned();
    SessionPlace { recording, at }
}

fn turn(turn: Turn) -> Response {
    Response::ChatNow(ChatNow {
        recording: "r".to_owned(),
        turn,
        has_unsent_text: false,
    })
}

impl App {
    /// The agent has a chat too, and its terminal is at 900.
    fn with_chat() -> Self {
        let app = Self::open();
        app.fake.say(&Response::SessionFound {
            place: place(900),
            has_chat: true,
        });
        app.fake.say(&Response::SessionCaughtUp);
        app.until(|stand| stand.has_chat && stand.can_type);
        app
    }

    fn until_chat(&self, is_so: impl Fn(&ChatStand) -> bool) -> ChatStand {
        let stand = self.until(|stand| stand.chat.as_ref().is_some_and(&is_so));
        stand.chat.unwrap()
    }

    /// The chat is open, and the agent is at `turn`.
    fn in_chat(now: Turn) -> Self {
        let app = Self::with_chat();
        app.show_chat(now, 2);
        app
    }

    /// In the conversation that is opened as the one with this number.
    fn show_chat(&self, now: Turn, number: usize) {
        self.talk.show(View::Chat);
        wait_for(|| self.fake.typed().len() == number);
        self.fake.say(&turn(now));
        self.until(|_| self.talk.shared.state().can_chat());
    }

    /// Those that were sent for the chat.
    fn asked(&self) -> Vec<Request> {
        let mut all = self.fake.requests();
        all.retain(|it| matches!(it, Request::SayToAgent { .. } | Request::AnswerAgent { .. }));
        all
    }
}

#[test]
fn the_same_conversation_is_a_terminal_or_a_chat_and_nothing_comes_twice() {
    let app = App::with_chat();
    let here = output("here");
    app.fake.say(&here);
    app.until_shown("here");
    app.show_chat(Turn::Ready, 2);
    let stand = app.talk.stand();
    assert!(stand.view == View::Chat && !stand.can_type && stand.says.is_none());
    assert!(!app.talk.send_text("yes"));
    app.fake.say(&Response::ChatEntries {
        from: 0,
        entries: vec![Entry {
            number: 0,
            at: None,
            what: EntryKind::NotShown,
        }],
        has_earlier: true,
    });
    app.until_chat(|chat| chat.has_earlier);
    assert_eq!(app.talk.chat_rows(0).rows.len(), 1);
    app.talk.show_earlier();
    wait_for(|| app.fake.typed().len() == 3);
    let last = app.fake.requests().into_iter().filter_map(|it| match it {
        Request::FollowChat { last, .. } => Some(last),
        _ => None,
    });
    assert_eq!(last.collect::<Vec<_>>(), [LAST_ENTRIES, LAST_ENTRIES * 5]);

    app.talk.show(View::Terminal);
    let stand = app.until(|stand| stand.can_type);
    assert!(stand.view == View::Terminal && stand.chat.is_none());
    let length = serde_json::to_vec(&here).unwrap().len() as u64 + 1;
    let Some(Request::Attach { place: known, .. }) = app.fake.requests().pop() else {
        panic!("it does not go back to the terminal");
    };
    assert_eq!(known, Some(place(900 + length)));
    app.fake.say(&output("\r\nthere"));
    app.until_shown("there");
    app.until_shown("here");
}

#[test]
fn what_was_typed_arrives_before_the_view_changes() {
    let app = App::with_chat();
    app.fake.be_stuck(true);
    assert!(app.talk.send_text("go on"));
    app.talk.show(View::Chat);
    let stand = app.until(|stand| stand.view == View::Chat);
    assert!(!stand.can_type);
    app.talk.show(View::Terminal);
    app.until(|stand| stand.view == View::Terminal && stand.can_type);
    app.talk.show(View::Chat);
    wait_for(|| app.inputs(0) == "go on\r");
    app.fake.be_stuck(false);
    wait_for(|| app.fake.typed().len() == 2);
    assert_eq!(app.talk.stand().unsure, []);
    assert_eq!(app.kept.all(), [""; 0]);
}

#[test]
fn an_agent_without_a_chat_stays_in_its_terminal() {
    let app = App::with_chat();
    let refusal = Response::error(ErrorCode::NoChat, "only a terminal");
    app.fake.has_no_chat();
    app.fake.answer_in_turn([refusal]);
    app.talk.show(View::Chat);
    let stand = app.until(|stand| !stand.has_chat);
    assert_eq!((stand.view, stand.phase), (View::Terminal, Phase::Open));
    app.until(|stand| stand.can_type);
}

#[test]
fn a_text_from_the_chat_goes_once_and_what_became_of_it_is_said() {
    let app = App::in_chat(Turn::Ready);
    let outcome = TextOutcome::Taken;
    app.fake.answer_in_turn([Response::AgentTold { outcome }]);
    app.talk.say("Go on", None, false);
    assert_eq!(
        app.until_chat(|chat| chat.field.sent == 1).waiting,
        ["Go on"]
    );
    assert_eq!(app.kept.all(), [""; 0]);

    // No answer comes.
    app.talk.say("Test", None, true);
    app.until_chat(|chat| chat.notice.is_some());
    let asked = app.asked().into_iter().map(|it| match it {
        Request::SayToAgent {
            recording,
            id,
            text,
            erase,
            ..
        } => {
            assert_eq!(recording, "r");
            (id, text, erase)
        }
        other => panic!("another request: {other:?}"),
    });
    let asked: Vec<_> = asked.collect();
    assert_eq!(asked.len(), 1 + TRIES as usize);
    assert!(asked[1..].iter().all(|it| *it == asked[1]));
    assert_eq!((&*asked[1].1, asked[1].2), ("Test", true));
    assert_ne!(asked[0].0, asked[1].0);
    assert_eq!(app.until_chat(|_| true).field.sent, 1);
    assert_eq!(app.kept.all(), [""; 0]);

    let refusal = Response::error(ErrorCode::RequestFailed, "it has ended");
    app.fake.answer_in_turn([refusal]);
    app.talk.say("Test", None, false);
    let chat = app.until_chat(|chat| chat.field.can_send && chat.notice.is_some());
    assert_eq!(chat.notice.unwrap().says, "It has ended");
    assert_eq!(app.asked().len(), 2 + TRIES as usize);
}

#[test]
fn a_text_from_a_chat_that_closed_is_said_at_the_next_opening() {
    let kept = Kept::default();
    for (outcome, left) in [
        (Ok(TextOutcome::NotTaken), vec!["go on".to_owned()]),
        (Ok(TextOutcome::Taken), Vec::new()),
    ] {
        kept.0.lock().unwrap().clear();
        let mut state = State::new(Box::new(kept.clone()), Instant::now());
        kept.sent("go on");
        state.closes = true;
        state.hear_of_text("go on", outcome);
        assert_eq!(kept.all(), left);
    }
}

#[test]
fn a_press_goes_to_the_question_that_was_shown() {
    let question = Question::Permit {
        operation: Operation::Command {
            command: "ls".to_owned(),
        },
        details: Vec::new(),
        for_conversation: Vec::new(),
    };
    let app = App::in_chat(Turn::Asks(Box::new(Asked {
        id: "q".to_owned(),
        can_answer: true,
        subagent: None,
        question,
    })));
    let outcome = AnswerOutcome::Taken;
    app.fake
        .answer_in_turn([Response::AgentAnswered { outcome }]);
    app.talk.press("other", Press::Yes, "");
    app.talk.say("No", None, false);
    app.talk.press("q", Press::Yes, "");
    let chat = app.until_chat(|chat| chat.notice.is_some());
    assert_eq!(chat.notice.unwrap().says, "Allowed");
    let whom = Whom::Task(first());
    let reply = Reply::Yes {
        for_conversation: false,
    };
    let answer = Request::AnswerAgent {
        of: whom.agent(),
        question: "q".to_owned(),
        reply,
    };
    assert_eq!(app.asked(), [answer]);

    let refusal = Response::error(ErrorCode::RequestFailed, "it has ended");
    app.fake.answer_in_turn([refusal]);
    app.talk.break_off();
    app.until_chat(|chat| { chat.notice.as_ref() }.is_some_and(|it| it.says == "It has ended"));
    let request = Request::BreakOffAgent {
        of: whom.agent(),
        recording: "r".to_owned(),
    };
    assert!(app.fake.requests().contains(&request));
}

#[test]
fn without_a_way_nothing_is_sent_from_the_chat() {
    let app = App::in_chat(Turn::Ready);
    app.fake.be_unreachable(Some("no route to host"));
    app.fake.cut();
    let chat = app.until(|stand| stand.why.is_some()).chat.unwrap();
    assert!(!chat.field.can_send);
    app.talk.say("Go on", None, false);
    app.talk.press("q", Press::Yes, "");

    app.fake.be_unreachable(None);
    wait_for(|| app.fake.typed().len() == 3);
    app.fake.say(&turn(Turn::Ready));
    app.until_chat(|chat| chat.field.can_send);
    assert_eq!(app.asked(), []);
}

#[test]
fn a_program_that_is_started_again_begins_with_an_empty_terminal() {
    let now = Instant::now();
    let mut state = State::new(Box::new(Kept::default()), now);
    state.hear(Shown::Output(b"x".to_vec()), &place(9), now);
    // A connection that breaks before it told anything changes nothing.
    state.hear(Shown::Lost(String::new()), &SessionPlace::default(), now);
    assert_eq!(state.place, place(9));
    state.start_again(now);
    assert_eq!(state.place, place(9));
    state.end();
    state.start_again(now);
    assert_eq!(
        (state.place, state.phase),
        (SessionPlace::default(), Phase::Starting)
    );
}
