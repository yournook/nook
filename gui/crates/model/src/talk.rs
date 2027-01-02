//! A conversation in the terminal of an agent: that of a task, or the lead of a project or a group.
//!
//! An app shows a [`Talk`] and tells it how much room there is. It finds its way to the agent by
//! itself, and again whenever the connection is lost. What the person types is sent once at most:
//! what may not have arrived is said, and not sent again.

use std::collections::HashSet;
use std::hash::{BuildHasher as _, Hasher as _, RandomState};
use std::ops::Range;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use nook_client::unexpected;
use nook_protocol::chat::AgentOf;
use nook_protocol::protocol::{Request, Response, SessionPlace};
use nook_protocol::task::Task;
use nook_protocol::terminal::TerminalSize;
use nook_words::say;

use crate::ask::Answer;
use crate::card::{Mark, Now, Tone};
use crate::chat::{ChatStand, Help, Press, RowNews, Wish};
use crate::session::Shown;
use crate::status::Status;
use crate::terminal::keys::{Modifiers, Mouse};
use crate::terminal::{Colors, Cursor, Place, Row, Terminal, Viewed};
use crate::{LeadKey, Machine, MachineId, TaskKey};

mod state;

use state::{Replay, State, Visit};

const fn millis(usual: u64, in_tests: u64) -> Duration {
    Duration::from_millis(if cfg!(test) { in_tests } else { usual })
}

/// Before a lost way is tried again. Each time, it is twice as long.
const AGAIN_AFTER: Duration = millis(2000, 10);
const LONGEST_PAUSE: Duration = millis(30_000, 50);
/// A keyboard that comes up or a window that is pulled has many sizes until then.
const STEADY_AFTER: Duration = millis(150, 10);
/// Between two pictures.
const PICTURE: Duration = millis(33, 1);
/// In bytes, for one picture. Nothing more is read before the app has drawn it.
const MOST_UNSEEN: usize = 512 * 1024;
/// An app that draws nothing does not hold up the reading for longer.
const UNSEEN_FOR: Duration = Duration::from_secs(1);
/// How often it looks whether something has arrived.
const LOOK_AGAIN: Duration = millis(50, 1);
/// How often a text or an answer in the chat is sent over a way that gets lost.
const TRIES: u32 = 4;
/// Of a chat, at first.
const LAST_ENTRIES: usize = 200;
/// For what is on its way when the person leaves.
const LEAVES_AFTER: Duration = Duration::from_secs(2);
/// An agent that ends so soon after a text has arrived may not have read it.
const LAST_MOMENT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Whom {
    Task(TaskKey),
    Lead(LeadKey),
}

impl Whom {
    pub(crate) fn machine(&self) -> &MachineId {
        match self {
            Self::Task(key) => &key.machine,
            Self::Lead(key) => &key.machine,
        }
    }

    pub(crate) fn agent(&self) -> AgentOf {
        match self {
            Self::Task(key) => AgentOf::Task {
                project: key.project.clone(),
                task: key.task,
            },
            Self::Lead(key) => AgentOf::Lead(key.of.clone()),
        }
    }
}

/// Two ways to look at the same conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Terminal,
    /// Only for an agent that has one, see [`Stand::has_chat`]. It leaves the size of the terminal
    /// to those who look at it.
    Chat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The program is not there yet.
    Starting,
    Open,
    /// The person ended it, and the daemon has not answered yet.
    Finishing,
    Ended,
}

/// What the person typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Typed {
    /// From the field. An enter goes after it.
    Text(String),
    /// By the name on the key.
    Key(String),
}

/// What the person types straight into the terminal, where they see whether it arrived.
#[derive(Clone, Copy, Debug)]
pub enum Direct<'a> {
    /// As in [`keys::key`](crate::terminal::keys).
    Key(&'a str, Modifiers),
    /// From the keyboard or the input method.
    Text(&'a str),
    Paste(&'a str),
    /// In a cell of the screen.
    Mouse(Mouse, Modifiers, (u16, u16)),
}

impl Direct<'_> {
    /// `None` if the program in this terminal has no use for it.
    #[must_use]
    pub fn bytes(self, terminal: &Terminal) -> Option<Vec<u8>> {
        match self {
            Self::Key(name, modifiers) => terminal.key(name, modifiers),
            Self::Text(text) => Some(text.as_bytes().to_vec()),
            Self::Paste(text) => Some(terminal.paste(text)),
            Self::Mouse(event, modifiers, cell) => terminal.mouse(event, modifiers, cell),
        }
    }
}

/// Everything about the conversation but what the terminal shows.
#[derive(Clone, Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is about something of its own"
)]
pub struct Stand {
    pub phase: Phase,
    /// What to say instead of the state of the task while nobody can type.
    pub says: Option<&'static str>,
    /// Why there is no way to the agent, or why the conversation is over.
    pub why: Option<String>,
    /// That of the project or the group of a lead.
    pub name: String,
    /// What the program of the lead does not know yet.
    pub behind: Option<String>,
    /// What is typed goes to the agent.
    pub can_type: bool,
    /// Only for a lead.
    pub can_clear: bool,
    pub can_start_again: bool,
    /// The oldest first.
    pub unsure: Vec<Typed>,
    /// Whether there is another view to show.
    pub has_chat: bool,
    pub view: View,
    /// `None` in the terminal.
    pub chat: Option<ChatStand>,
}

pub struct Picture {
    /// All rows that can be scrolled to, of which the last ones are the screen.
    pub rows: Range<usize>,
    pub size: TerminalSize,
    /// The first row that was asked for, and is there.
    pub first: usize,
    /// Those of the asked ones that look different from the last picture.
    pub news: Vec<(usize, Row)>,
    pub cursor: Option<Cursor>,
    /// The mouse is for the program, and a finger turns its wheel instead of scrolling back.
    pub takes_wheel: bool,
}

impl Picture {
    /// From the row `from` on, or the last rows of the screen. `viewed` is what the one who draws
    /// has of it already.
    #[must_use]
    pub fn of(
        terminal: &mut Terminal,
        viewed: &mut Viewed,
        from: Option<usize>,
        count: usize,
        colors: &Colors,
    ) -> Self {
        let rows = terminal.rows();
        let last = rows.end.saturating_sub(count).max(rows.start);
        let first = from.map_or(last, |from| from.clamp(rows.start, last));
        Self {
            size: terminal.size(),
            first,
            news: viewed.news(terminal, first..first + count, colors),
            cursor: terminal.cursor(),
            takes_wheel: terminal.takes_mouse(),
            rows,
        }
    }
}

/// Where an app keeps the texts that were sent until they have arrived, so that none is gone without
/// a word if the app ends before.
pub trait Texts: Send {
    /// From an earlier time, of which nobody knows whether they have arrived.
    fn all(&self) -> Vec<String>;
    /// It is on its way from now on.
    fn sent(&self, text: &str);
    /// It is there, or the person knows that it may not be.
    fn arrived(&self, text: &str);
}

/// For an app that has no field for a text.
pub struct NoTexts;

impl Texts for NoTexts {
    fn all(&self) -> Vec<String> {
        Vec::new()
    }

    fn sent(&self, _: &str) {}

    fn arrived(&self, _: &str) {}
}

/// To drop it leaves the conversation, once what was typed has arrived. The agent goes on.
pub struct Talk {
    shared: Arc<Shared>,
}

struct Shared {
    machine: Arc<Machine>,
    whom: Whom,
    changed: Box<dyn Fn() + Send + Sync>,
    state: Mutex<State>,
    moved: Condvar,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let changed = change(&mut self.state());
        self.moved.notify_all();
        changed
    }

    fn wait<'a>(
        &'a self,
        state: MutexGuard<'a, State>,
        until: Option<Instant>,
    ) -> MutexGuard<'a, State> {
        let Some(until) = until else {
            return self
                .moved
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        };
        let pause = until.saturating_duration_since(Instant::now());
        let waited = self.moved.wait_timeout(state, pause);
        waited.unwrap_or_else(PoisonError::into_inner).0
    }

    /// The thread that finds the way to the agent.
    fn keep(self: &Arc<Self>) {
        let mut state = self.state();
        while !state.is_closed {
            let at = state.may_connect().then_some(state.try_at);
            if at.is_none_or(|at| at > Instant::now()) {
                state = self.wait(state, at);
                continue;
            }
            drop(state);
            if self.is_worth_it() {
                self.connect();
            }
            state = self.state();
        }
    }

    /// After a loss, only once the app has its computer back, which knows whether there is still
    /// somebody to talk to.
    fn is_worth_it(&self) -> bool {
        let snapshot = self.machine.snapshot();
        let is_online = snapshot.link.is_online();
        self.change(|state| {
            if state.lost.is_none() {
                return true;
            }
            let task = match &self.whom {
                // One that waits for its start does not talk yet.
                Whom::Task(key) if state.phase != Phase::Starting => Some(snapshot.task(key)),
                _ => None,
            };
            if is_online && task.is_some_and(|task| !task.is_some_and(Task::has_open_talk)) {
                state.end();
                return false;
            }
            if !is_online {
                state.try_at = Instant::now() + AGAIN_AFTER;
            }
            is_online
        })
    }

    fn connect(self: &Arc<Self>) {
        let (number, starts, size, place, last) = {
            let mut state = self.state();
            if !state.may_connect() {
                return;
            }
            let (number, starts) = state.begin();
            let size = state.room.filter(|_| state.view == View::Terminal);
            (number, starts, size, state.place.clone(), state.last)
        };
        let show = {
            let shared = Arc::clone(self);
            move |shown, place: &SessionPlace| shared.hear(number, shown, place)
        };
        let started = match &self.whom {
            Whom::Lead(key) if starts => self.machine.start_lead(key).map(Some),
            _ => Ok(None),
        };
        let answer = started.and_then(|with| {
            let session = match size {
                Some(size) => self.machine.attach(&self.whom, size, place, show),
                None => self.machine.follow_chat(&self.whom, last, show),
            };
            Ok((with, session?))
        });
        self.change(|state| {
            // It ended in the meantime, or the person left.
            if state.number != number {
                return;
            }
            state.is_connecting = false;
            match answer {
                Ok((started_with, session)) => {
                    state.started_with = started_with.or(state.started_with.take());
                    state.visit = Some(Visit { session, size });
                }
                Err(failure) if failure.is_refusal() => state.refuse(failure.says().to_owned()),
                Err(failure) => state.lose(failure.says().to_owned(), Instant::now()),
            }
            state.is_new = true;
        });
    }

    /// In the thread that reads. While the app has not drawn what came before, this one waits.
    fn hear(&self, number: u64, shown: Shown, place: &SessionPlace) {
        let mut state = self.state();
        let since = Instant::now();
        while state.number == number && state.unseen >= MOST_UNSEEN && since.elapsed() < UNSEEN_FOR
        {
            state = self.wait(state, Some(since + UNSEEN_FOR));
        }
        if state.number == number && !state.is_closed {
            state.hear(shown, place, Instant::now());
            self.moved.notify_all();
        }
    }

    /// Does what the person wants in the chat. It blocks.
    fn grant(&self, wish: Wish) {
        match wish {
            Wish::Say {
                recording,
                text,
                erase,
            } => {
                let request = Request::SayToAgent {
                    of: self.whom.agent(),
                    recording,
                    id: new_id(),
                    text: text.clone(),
                    erase,
                };
                let outcome = self.ask(&request, |answer| match answer {
                    Response::AgentTold { outcome } => Ok(outcome),
                    other => Err(unexpected(other).into()),
                });
                self.change(|state| state.hear_of_text(&text, outcome));
            }
            Wish::Answer { question, reply } => {
                let request = Request::AnswerAgent {
                    of: self.whom.agent(),
                    question,
                    reply: reply.clone(),
                };
                let outcome = self.ask(&request, |answer| match answer {
                    Response::AgentAnswered { outcome } => Ok(outcome),
                    other => Err(unexpected(other).into()),
                });
                self.change(|state| {
                    state.chat.hear_of_answer(&reply, outcome);
                    state.is_new = true;
                });
            }
        }
    }

    /// Asks again after a loss. That is safe, because the daemon does nothing twice of what has the
    /// same ID.
    fn ask<T>(&self, request: &Request, read: impl Fn(Response) -> Answer<T>) -> Result<T, String> {
        let mut pause = AGAIN_AFTER;
        for _ in 1..TRIES {
            match self.machine.ask(self.whom.machine(), request) {
                Err(failure) if !failure.is_refusal() => {}
                answer => return said(answer, read),
            }
            thread::sleep(pause);
            pause *= 2;
        }
        said(self.machine.ask(self.whom.machine(), request), read)
    }

    /// The thread that does everything that has its time, and tells the app.
    fn tell(&self) {
        let mut state = self.state();
        loop {
            let now = Instant::now();
            let could_connect = state.may_connect();
            let next = state.go_on(now);
            if !could_connect && state.may_connect() {
                // For the other thread.
                self.moved.notify_all();
            }
            if state.is_closed {
                break;
            }
            if !state.is_new || now < state.told_at + PICTURE {
                state = self.wait(state, next);
                continue;
            }
            (state.is_new, state.told_at) = (false, now);
            if state.closes {
                continue;
            }
            drop(state);
            (self.changed)();
            state = self.state();
        }
        self.moved.notify_all();
    }
}

impl Talk {
    /// Returns at once. It begins with the first [`Talk::set_room`]. `changed` is called from a
    /// thread of its own, and never more often than a person can see.
    #[must_use]
    pub fn open(
        machine: Arc<Machine>,
        whom: Whom,
        texts: impl Texts + 'static,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let shared = Arc::new(Shared {
            machine,
            whom,
            changed: Box::new(changed),
            state: Mutex::new(State::new(Box::new(texts), Instant::now())),
            moved: Condvar::new(),
        });
        let keeper = Arc::clone(&shared);
        thread::spawn(move || keeper.keep());
        let teller = Arc::clone(&shared);
        thread::spawn(move || teller.tell());
        Self { shared }
    }

    /// What the app has room for. The agent hears of it once it stays the same for a moment.
    pub fn set_room(&self, room: TerminalSize) {
        self.shared.change(|state| {
            if state.room != Some(room) {
                (state.room, state.room_since) = (Some(room), Instant::now());
            }
        });
    }

    /// The app goes to the background, where the system can end its connections without a word.
    pub fn leave(&self) {
        self.shared.change(|state| {
            (state.is_here, state.left_at) = (false, Instant::now());
        });
    }

    pub fn come_back(&self) {
        self.shared.change(|state| {
            if !std::mem::replace(&mut state.is_here, true) {
                // Nobody knows whether the connection from before is still one.
                state.hang_up();
                state.try_now(Instant::now());
            }
        });
    }

    /// From the next moment on. What was typed still arrives.
    pub fn show(&self, view: View) {
        self.shared.change(|state| state.show(view, Instant::now()));
    }

    /// The rows of the chat that are not in the `known` version, which the app has. 0 is the version
    /// of an app without any.
    #[must_use]
    pub fn chat_rows(&self, known: u64) -> RowNews {
        self.shared.state().chat.rows(known)
    }

    pub fn show_earlier(&self) {
        self.shared
            .change(|state| state.show_earlier(Instant::now()));
    }

    /// Sends what is in the field of the chat. `answers` is that of the
    /// [`Field`](crate::chat::Field) that the person saw, so that a text never answers a question
    /// that came meanwhile. With `erase`, what somebody typed in the terminal and did not send is
    /// gone. The app keeps the text until the field says that it was sent.
    pub fn say(&self, text: &str, answers: Option<&str>, erase: bool) {
        self.grant(|state| state.say(text, answers, erase));
    }

    /// Does what this button of the question with this ID says. What is `written` in the field goes
    /// along with a no.
    pub fn press(&self, question: &str, press: Press, written: &str) {
        self.grant(|state| state.press(question, press, written));
    }

    fn grant(&self, wish: impl FnOnce(&mut State) -> Option<Wish>) {
        if let Some(wish) = self.shared.change(wish) {
            let shared = Arc::clone(&self.shared);
            thread::spawn(move || shared.grant(wish));
        }
    }

    /// Stops what the agent does now. It blocks.
    pub fn break_off(&self) {
        let recording = self.shared.state().chat.recording().map(str::to_owned);
        // Without one, nothing of the agent was shown yet.
        let Some(recording) = recording else { return };
        let of = self.shared.whom.agent();
        let request = Request::BreakOffAgent { of, recording };
        let machine = self.shared.whom.machine();
        if let Err(failure) = self.shared.machine.ask(machine, &request) {
            self.shared.change(|state| {
                state.chat.tell(failure.says().to_owned(), Help::None);
                state.is_new = true;
            });
        }
    }

    /// Returns whether it goes to the agent. Otherwise nothing of it does, and the person still has
    /// it.
    #[must_use]
    pub fn send_text(&self, text: &str) -> bool {
        self.shared.change(|state| state.send_text(text))
    }

    /// Like [`Talk::send_text`], for a key as in [`keys::key`](crate::terminal::keys) or for a
    /// character.
    #[must_use]
    pub fn send_key(&self, name: &str, modifiers: Modifiers) -> bool {
        self.shared.change(|state| state.send_key(name, modifiers))
    }

    /// `None` if the program has no use for it. Otherwise whether it goes there.
    #[must_use]
    pub fn type_in(&self, typed: Direct<'_>) -> Option<bool> {
        self.shared.change(|state| state.type_in(typed, 1))
    }

    /// Up if `rows` is negative, at a cell of the screen.
    pub fn turn_wheel(&self, rows: i32, cell: (u16, u16)) {
        let event = if rows < 0 {
            Mouse::WheelUp
        } else {
            Mouse::WheelDown
        };
        let turned = Direct::Mouse(event, Modifiers::default(), cell);
        let times = rows.unsigned_abs().min(100) as usize;
        self.shared.change(|state| state.type_in(turned, times));
    }

    /// What the program wrote to the clipboard since this was asked last. Only the app knows whether
    /// the person wanted that.
    #[must_use]
    pub fn take_copied(&self) -> Option<String> {
        self.shared.state().terminal.take_copied()
    }

    /// The person knows of it now.
    pub fn forget_unsure(&self) {
        self.shared.change(State::forget_unsure);
    }

    /// As [`Picture::of`]. `None` while everything that was printed before comes again: the last
    /// picture stays meanwhile.
    #[must_use]
    pub fn picture(
        &self,
        viewed: &mut Viewed,
        from: Option<usize>,
        count: usize,
        colors: &Colors,
    ) -> Option<Picture> {
        self.shared.change(|state| {
            state.unseen = 0;
            let is_there = state.replay != Replay::Runs;
            is_there.then(|| Picture::of(&mut state.terminal, viewed, from, count, colors))
        })
    }

    /// The word at a place, or what is there instead of one.
    #[must_use]
    pub fn word_at(&self, at: Place) -> (Place, Place) {
        self.shared.state().terminal.word_at(at)
    }

    #[must_use]
    pub fn text(&self, from: Place, to: Place) -> String {
        self.shared.state().terminal.text(from, to)
    }

    /// With what the computer knows now.
    #[must_use]
    pub fn stand(&self) -> Stand {
        let snapshot = self.shared.machine.snapshot();
        let lead = match &self.shared.whom {
            Whom::Lead(key) => Some(&key.of),
            Whom::Task(_) => None,
        };
        let mut state = self.shared.state();
        if let Some(of) = lead {
            state.name = snapshot
                .name_of_lead(of)
                .or_else(|| Some(state.name.clone()).filter(|name| !name.is_empty()))
                .unwrap_or_else(|| of.as_str().to_owned());
            state.gone = snapshot.lead_is_gone(of, &state.name);
            if state.gone.is_some() && state.phase != Phase::Ended {
                state.end();
                self.shared.moved.notify_all();
            }
        }
        let has_ended = state.phase == Phase::Ended;
        let started_with = state.started_with.as_ref().filter(|_| !has_ended);
        // Without its computer, nothing is tried, and the computer knows why.
        let lost =
            { state.lost.as_ref() }.map(|why| snapshot.link.says().unwrap_or_else(|| why.clone()));
        let why = state.gone.as_ref().or(state.failure.as_ref());
        Stand {
            phase: state.phase,
            says: says(&state, lead.is_some()),
            why: why.cloned().or(lost),
            name: state.name.clone(),
            behind: lead
                .zip(started_with)
                .and_then(|(of, with)| snapshot.lead_is_behind(of, with)),
            can_type: state.can_type(),
            can_clear: lead.is_some()
                && !state.is_connecting
                && state.phase != Phase::Starting
                && state.gone.is_none(),
            can_start_again: has_ended
                && state.gone.is_none()
                && (lead.is_some() || state.failure.is_some()),
            unsure: state.unsure.clone(),
            has_chat: state.has_chat,
            view: state.switches.map_or(state.view, |(view, _)| view),
            chat: (state.view == View::Chat).then(|| state.chat.stand(state.can_chat())),
        }
    }

    /// Begins anew with a program that has ended, or that did not begin.
    pub fn start_again(&self) {
        self.shared
            .change(|state| state.start_again(Instant::now()));
    }

    /// Ends the conversation about a task, and then the gates run. It blocks.
    pub fn finish(&self) -> Answer<()> {
        let Whom::Task(key) = &self.shared.whom else {
            return Ok(());
        };
        let set = |from: Phase, to: Phase| {
            self.shared.change(|state| {
                let is_so = state.phase == from;
                if is_so {
                    (state.phase, state.is_new) = (to, true);
                }
                is_so
            })
        };
        if !set(Phase::Open, Phase::Finishing) {
            return Ok(());
        }
        let answer = self.shared.machine.finish_conversation(key);
        if answer.is_err() && !set(Phase::Finishing, Phase::Open) {
            // It has ended by itself in the meantime.
            return Ok(());
        }
        answer
    }

    /// Ends the conversation with the lead, and the next one begins anew. It blocks.
    pub fn clear(&self) -> Answer<()> {
        match &self.shared.whom {
            Whom::Lead(key) => self.shared.machine.clear_lead(key),
            Whom::Task(_) => Ok(()),
        }
    }
}

impl Drop for Talk {
    fn drop(&mut self) {
        self.leave();
        self.shared.change(|state| state.closes = true);
    }
}

fn said<T>(answer: Answer<Response>, read: impl Fn(Response) -> Answer<T>) -> Result<T, String> {
    answer
        .and_then(read)
        .map_err(|failure| failure.says().to_owned())
}

/// For a text, which is typed once however often it is sent with the same one.
fn new_id() -> String {
    let random = || RandomState::new().build_hasher().finish();
    format!("{:016x}{:016x}", random(), random())
}

fn says(state: &State, is_lead: bool) -> Option<&'static str> {
    let of_whom = |agent, lead| if is_lead { lead } else { agent };
    Some(match state.phase {
        Phase::Ended => say!("The conversation has ended"),
        _ if state.lost.is_some() => of_whom(
            say!("No way to the agent, trying again"),
            say!("No way to the lead, trying again"),
        ),
        Phase::Starting => of_whom(
            say!("The agent has not started"),
            say!("The lead has not started"),
        ),
        _ if state.replay == Replay::Runs => say!("Catching up"),
        _ if state.visit.is_none() || state.replay == Replay::Expected => say!("Connecting"),
        Phase::Open | Phase::Finishing => return None,
    })
}

impl Stand {
    /// Whether [`status`] says where it stands, and not [`Stand::says`]. Once the task has gone on,
    /// its state is about the review.
    #[must_use]
    pub fn is_told_by(&self, task: &Task) -> bool {
        self.says.is_none() || self.phase == Phase::Ended && task.is_talking()
    }
}

/// The conversations of this device in which the person says that it is decided, each with its
/// beginning.
#[derive(Default)]
pub struct Decided(HashSet<(TaskKey, SystemTime)>);

impl Decided {
    #[must_use]
    pub fn has(&self, key: &TaskKey, task: &Task) -> bool {
        task.is_talking() && self.0.contains(&(key.clone(), task.state_since))
    }

    pub fn set(&mut self, key: &TaskKey, task: &Task, is_decided: bool) {
        let conversation = (key.clone(), task.state_since);
        if is_decided {
            self.0.insert(conversation);
        } else {
            self.0.remove(&conversation);
        }
    }
}

/// Where the conversation about a task stands. Once it is over, that of the task. `more` is what the
/// app knows of its changes.
#[must_use]
pub fn status(task: &Task, phase: Phase, is_decided: bool, more: String, now: Now<'_>) -> Status {
    let ends = matches!(phase, Phase::Finishing | Phase::Ended) && task.is_talking();
    let (mark, tone, name, more) = if ends {
        let more = say!("Its changes are committed, and then the gates run").to_owned();
        (Mark::Turns, Tone::Talks, say!("The session ends"), more)
    } else if phase != Phase::Open {
        return Status::of(task, None, 0, now);
    } else if is_decided {
        (Mark::Good, Tone::Done, say!("Decided"), more)
    } else {
        (Mark::Asks, Tone::Waits, say!("Undecided"), more)
    };
    Status {
        mark,
        tone,
        name: name.to_owned(),
        more,
        next: say!("Next: the gates").to_owned(),
    }
}

#[cfg(test)]
mod tests;
