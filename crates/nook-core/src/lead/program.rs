//! The program of a lead while it runs: what it said, who is attached to it, and whether it ends.
//!
//! Everything here answers at once. So the end of a program is decided in one step with what it
//! does then, and a message that comes just before it counts.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use nook_agent::{Answer, Message, Operation, Refusal, Said};
use tokio::sync::watch;
use tokio::time::Instant;

use super::decide::{Does, Signs, does, is_idle};
use super::record::Talk;
use crate::operation::{Guard, is_id};
use crate::project::Project;
use crate::terminal::{Attachment, Terminal, TerminalSize};

/// The program of a lead, from right before it starts until everything about its end is recorded.
#[derive(Debug)]
pub(crate) struct Program {
    /// What proves that its hook talks.
    pub(crate) secret: String,
    pub(crate) terminal: Terminal,
    guard: Guard,
    /// The project when it started. It can be gone by the end.
    pub(crate) project: Project,
    /// What the person was told when it started.
    pub(crate) said: Vec<String>,
    state: Mutex<State>,
    over: watch::Sender<bool>,
}

#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a fact of its own that the hook or a client tells"
)]
struct State {
    session: Option<String>,
    transcript: Option<PathBuf>,
    has_message: bool,
    /// Whether it has answered while no client was there, and none has come since.
    is_answered: bool,
    is_heard: bool,
    in_turn: bool,
    clients: usize,
    /// Whether a client has got [`Program::said`] and the record still has it as news.
    is_told: bool,
    /// When the last client left it, or when it started.
    left_at: Instant,
    /// Why Nook ends it, a sentence.
    ends: Option<String>,
}

impl State {
    /// Takes in what `message` says about the conversation, and returns whether that is new. The
    /// file of another conversation does not count for this one.
    fn take_conversation(&mut self, message: &Message) -> bool {
        let (session, transcript) = match message.session.clone() {
            Some(session) if !is_id(&session) => (None, None),
            session => (session, message.transcript.clone()),
        };
        if session.is_some() && session != self.session {
            // The person can have gone on in an earlier one there, and that has messages.
            self.has_message |= self.session.is_some();
            (self.session, self.transcript) = (session, transcript);
            return true;
        }
        let is_new = transcript.is_some() && transcript != self.transcript;
        if is_new {
            self.transcript = transcript;
        }
        is_new
    }
}

/// What the hook of a program told, once it is taken in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Heard {
    /// Whether it said something new about its conversation, which has to be recorded.
    pub(crate) is_news: bool,
    /// Whether the program worked right before it said that.
    pub(crate) worked: bool,
}

impl Program {
    /// The program that is about to start on `terminal` in the conversation `talk`.
    pub(crate) fn new(
        secret: String,
        terminal: Terminal,
        guard: Guard,
        project: Project,
        talk: &Talk,
        said: Vec<String>,
    ) -> Arc<Self> {
        Arc::new(Self {
            secret,
            terminal,
            guard,
            project,
            said,
            state: Mutex::new(State {
                session: talk.session.clone(),
                transcript: talk.transcript.clone(),
                has_message: talk.has_message,
                is_answered: talk.is_answered,
                is_heard: false,
                in_turn: false,
                clients: 0,
                is_told: false,
                left_at: Instant::now(),
                ends: None,
            }),
            over: watch::Sender::new(false),
        })
    }

    /// Takes in what its hook tells. `None` if it is about to end, and then it has no say anymore.
    pub(crate) fn hear(&self, message: &Message) -> Option<Heard> {
        let mut state = self.state();
        if state.ends.is_some() {
            return None;
        }
        let is_news = state.take_conversation(message);
        let mut signs = self.signs(&state);
        self.terminal
            .watch
            .in_session(|session, now| match &message.said {
                Said::Notifies { needs_answer: true } => session.asks(now),
                // Nobody knows what another one means for a question.
                Said::Notifies {
                    needs_answer: false,
                } => {}
                Said::Prompted => {
                    signs.rests = session.take_waited(now);
                    session.got_message(now);
                }
                _ => session.goes_on(),
            });
        match &message.said {
            Said::Prompted => (state.in_turn, state.has_message) = (true, true),
            // A turn can begin without a message, such as when a job of the program ends.
            Said::Asks { .. } => state.in_turn = true,
            Said::Ends { .. } => {
                state.in_turn = false;
                state.is_answered |= state.clients == 0;
            }
            Said::Started | Said::Notifies { .. } | Said::Ended { .. } => {}
        }
        state.is_heard = true;
        Some(Heard {
            is_news,
            worked: does(signs) == Does::Works,
        })
    }

    /// What Nook says to `operation` of the lead, which changes nothing.
    pub(crate) fn answer(&self, operation: &Operation) -> Answer {
        match operation {
            Operation::Edit { .. } => Answer::Refuse(Refusal {
                reason: "Nothing was changed, because the lead of a project changes no files."
                    .to_owned(),
                instead: "Say what is to be changed, so that the person can start a task for it. \
                          This also holds if they asked you for it."
                    .to_owned(),
            }),
            _ => self.guard.answer(operation),
        }
    }

    /// Writes down in `talk` what is known of the conversation by now.
    pub(crate) fn note(&self, talk: &mut Talk) {
        let state = self.state();
        talk.session.clone_from(&state.session);
        talk.transcript.clone_from(&state.transcript);
        talk.has_message = state.has_message;
        talk.is_answered = state.is_answered;
    }

    /// Whether it has answered while no client was there, and none has come since.
    pub(crate) fn is_answered(&self) -> bool {
        self.state().is_answered
    }

    /// What it does now.
    pub(crate) fn does(&self) -> Does {
        does(self.signs(&self.state()))
    }

    /// Whether it is in the middle of an answer for which it [has to go on](Does::holds_up).
    pub(crate) fn is_busy(&self) -> bool {
        self.does().holds_up()
    }

    fn signs(&self, state: &State) -> Signs {
        let (mut rests, mut asks_for) = (false, None);
        self.terminal.watch.in_session(|session, now| {
            let activity = session.activity(now);
            // A turn can fail before the screen has shown how it looks while the lead works, and its
            // hook says nothing of that. Claude Code always moves something while it works.
            rests = activity.waits_for_user || activity.quiet_for(now).is_some();
            asks_for = session.asks_for(now);
        });
        Signs {
            is_heard: state.is_heard,
            in_turn: state.in_turn,
            rests,
            asks_for,
        }
    }

    /// Takes from `news`, what nobody was told yet, what a client has got with this program. It does
    /// so once, because the same can happen again.
    pub(crate) fn take_told(&self, news: &mut Vec<String>) {
        if std::mem::take(&mut self.state().is_told) {
            news.retain(|it| !self.said.contains(it));
        }
    }

    /// Whether its end is decided.
    pub(crate) fn is_ending(&self) -> bool {
        self.state().ends.is_some()
    }

    /// Whether it goes on for a client that wants to attach. It then does for a while.
    pub(crate) fn stays(&self) -> bool {
        let mut state = self.state();
        state.left_at = Instant::now();
        state.ends.is_none()
    }

    /// Attaches a client whose screen has `size`, unless the program is about to end. The client has
    /// asked for the lead before, so it has what there is to say.
    pub(crate) fn attach(self: &Arc<Self>, size: TerminalSize) -> Option<Attachment> {
        let mut state = self.state();
        if state.ends.is_some() {
            return None;
        }
        state.clients += 1;
        state.is_answered = false;
        state.is_told = true;
        let mut attachment = self.terminal.attach(size);
        attachment.with_lead = Some(Present(Arc::clone(self)));
        Some(attachment)
    }

    /// Ends it because of `why`, a sentence, unless it [has to go on](Does::holds_up). Returns whether
    /// it ends.
    pub(crate) fn end(&self, why: &str) -> bool {
        self.end_if(why, |_, does| !does.holds_up())
    }

    /// Ends it if nobody has been there for `limit` and it does not [have to go on](Does::holds_up).
    /// Returns whether it ends.
    pub(crate) fn end_if_idle(&self, limit: Duration) -> bool {
        let minutes = limit.as_secs() / 60;
        let why = format!(
            "Nook ended the program of the lead, because nobody was there for {minutes} minutes."
        );
        self.end_if(&why, |state, does| {
            is_idle(state.clients, does, state.left_at.elapsed(), limit)
        })
    }

    /// Ends it because of `why`, a sentence, whatever it does. Returns at once.
    pub(crate) fn stop(&self, why: &str) {
        self.end_if(why, |_, _| true);
    }

    /// Whoever runs it sees that its session is to end, and does the rest.
    fn end_if(&self, why: &str, may_end: impl FnOnce(&State, Does) -> bool) -> bool {
        let mut state = self.state();
        if state.ends.is_none() {
            if !may_end(&state, does(self.signs(&state))) {
                return false;
            }
            state.ends = Some(why.to_owned());
            self.terminal.finish();
        }
        true
    }

    /// Why Nook ends it, if it does. From now on, its hook has no say, also if it has ended by itself.
    pub(crate) fn close(&self) -> Option<String> {
        let mut state = self.state();
        let ends = state.ends.clone();
        state.ends.get_or_insert_default();
        ends
    }

    /// Whether the person has sent it a message, and its hook has never said anything.
    pub(crate) fn is_silent(&self) -> bool {
        let mut was_told = false;
        self.terminal.watch.in_session(|session, _| {
            was_told = session.was_told();
        });
        was_told && !self.is_heard()
    }

    /// Whether it has said anything through its hook.
    pub(crate) fn is_heard(&self) -> bool {
        self.state().is_heard
    }

    /// Says that everything about its end is recorded.
    pub(crate) fn set_over(&self) {
        self.over.send_replace(true);
    }

    /// Waits until everything about its end is recorded.
    pub(crate) async fn until_over(&self) {
        let mut over = self.over.subscribe();
        // It fails only without the sender, which is in here.
        let _ = over.wait_for(|&yes| yes).await;
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // A holder that panics leaves nothing half done.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A client that is attached to the program, until this is dropped.
#[derive(Debug)]
pub(crate) struct Present(Arc<Program>);

impl Drop for Present {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.clients -= 1;
        state.left_at = Instant::now();
    }
}

#[cfg(test)]
mod tests;
