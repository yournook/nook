//! What an agent asks its person, until somebody answers.
//!
//! An answer allows the agent to do something. So it is for one question alone, it is used once,
//! and only the record of the agent proves that the agent took it
//! (`docs/security-model.md#an-answer-in-a-conversation`).

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use nook_agent::chat::Noted;
use nook_protocol::chat::{AnswerOutcome, Question, Reply};
use tokio::sync::oneshot;
use tokio::time::timeout;

use super::Talk;
use super::proof::{Proof, Seen};
use crate::Error;

/// An agent goes on within less time after it got an answer.
const TAKEN_WITHIN: Duration = Duration::from_secs(5);

/// Where an agent writes of a conversation, and what a line there says.
#[derive(Debug, Clone)]
pub(super) struct Record {
    pub(super) path: PathBuf,
    pub(super) read: fn(&[u8]) -> Vec<Noted>,
    /// How long it was when the agent asked.
    pub(super) len: u64,
}

impl Talk {
    /// Only for the press of a person. It comes to an end also if nobody waits for the outcome.
    pub(crate) async fn answer(&self, id: &str, reply: Reply) -> Result<AnswerOutcome, Error> {
        let (open, mut proof) = {
            let mut state = self.state();
            let Some(at) = state.open.iter().position(|open| open.shown.id == id) else {
                return Ok(AnswerOutcome::AlreadyAnswered);
            };
            let shown = &state.open[at].shown;
            if !shown.can_answer {
                return Ok(AnswerOutcome::InTerminal);
            }
            if !shown.question.is_answered_by(&reply) {
                return Err(Error::other(
                    "this does not answer what the agent asks; answer it in the terminal",
                ));
            }
            let open = state.open.remove(at);
            if !open.is_hidden {
                state.unproven.push(id.to_owned());
            }
            state.claims.is_answered(id);
            let proof = Proof::new(id, open.record.clone(), open.key.clone(), &state.claims);
            (open, proof)
        };
        self.changed();
        if open.reply.send(reply.clone()).is_err() {
            self.is_proved(id);
            return Ok(AnswerOutcome::AlreadyAnswered);
        }
        let has_answers = matches!(open.shown.question, Question::Choose { .. });
        if let Ok(seen) = timeout(TAKEN_WITHIN, proof.seen(has_answers)).await {
            self.is_proved(id);
            return Ok(if counts(&reply, &open.shown.question, &seen) {
                AnswerOutcome::Taken
            } else {
                AnswerOutcome::AlreadyAnswered
            });
        }
        // That one was given up in the middle.
        let proof = Proof::new(id, open.record, open.key, &self.state().claims);
        let id = id.to_owned();
        self.once_seen(proof, move |talk| talk.is_proved(&id));
        Ok(AnswerOutcome::NotTaken)
    }

    fn is_proved(&self, id: &str) {
        let mut state = self.state();
        state.unproven.retain(|unproven| unproven != id);
        state.claims.forget(id);
        drop(state);
        self.changed();
    }

    /// The question stays open until the record says that somebody answered it. Returns whether
    /// nobody had answered it in the chat.
    fn leave_to_terminal(&self, id: &str) -> bool {
        let mut state = self.state();
        let Some(at) = state.open.iter().position(|open| open.shown.id == id) else {
            return false;
        };
        state.asked += 1;
        if state.open[at].record.is_none() {
            // Nothing would ever say that it was answered.
            state.open.remove(at);
            state.doubted_since = Some(SystemTime::UNIX_EPOCH);
            drop(state);
            self.changed();
            return true;
        }
        let open = &mut state.open[at];
        open.is_hidden = false;
        open.shown.can_answer = false;
        let (record, key) = (open.record.clone(), open.key.clone());
        let proof = Proof::new(id, record, key, &state.claims);
        drop(state);
        self.changed();
        let id = id.to_owned();
        self.once_seen(proof, move |talk| talk.close(&id));
        true
    }

    /// Does `then` once the record has the `proof`, unless the conversation ends before.
    fn once_seen(&self, mut proof: Proof, then: impl FnOnce(&Self) + Send + 'static) {
        let shared = std::sync::Arc::downgrade(&self.0);
        let mut state = self.state();
        while state.watching_records.try_join_next().is_some() {}
        state.watching_records.spawn(async move {
            proof.seen(false).await;
            if let Some(shared) = shared.upgrade() {
                then(&Self(shared));
            }
        });
    }
}

/// Whether `reply` is what the agent goes on with. Somebody can have given another answer in the
/// terminal at the same time.
fn counts(reply: &Reply, question: &Question, seen: &Seen) -> bool {
    match reply {
        Reply::Yes { .. } => seen.allowed == Some(true),
        Reply::No { .. } => seen.allowed == Some(false),
        Reply::Choose { .. } => {
            let mut given = question.answers(reply);
            let mut taken = seen.answers.clone();
            given.sort();
            taken.sort();
            given == taken
        }
    }
}

/// For the program that the agent runs to ask. To drop it is to ask no more.
#[derive(Debug)]
pub struct AsksPerson {
    talk: Talk,
    id: String,
    replied: oneshot::Receiver<Reply>,
    proof: Proof,
    place: Place,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Chat,
    ChatAndTerminal,
    /// The program of the agent ends, and the question is still open.
    LeftToTerminal,
}

impl AsksPerson {
    pub(super) fn new(
        talk: Talk,
        id: String,
        replied: oneshot::Receiver<Reply>,
        proof: Proof,
        is_hidden: bool,
    ) -> Self {
        Self {
            talk,
            id,
            replied,
            proof,
            place: if is_hidden {
                Place::Chat
            } else {
                Place::ChatAndTerminal
            },
        }
    }

    /// `None` if somebody answered in the terminal, or has to do that.
    pub(crate) async fn reply(&mut self) -> Option<Reply> {
        let is_hidden = self.place == Place::Chat;
        tokio::select! {
            biased;
            reply = &mut self.replied => return reply.ok(),
            _ = self.proof.seen(false) => return None,
            () = self.talk.until(|it| it.state().watching > 0), if is_hidden => {}
        }
        if self.talk.leave_to_terminal(&self.id) {
            self.place = Place::LeftToTerminal;
            return None;
        }
        (&mut self.replied).await.ok()
    }
}

impl Drop for AsksPerson {
    fn drop(&mut self) {
        if self.place != Place::LeftToTerminal {
            self.talk.close(&self.id);
        }
    }
}

#[cfg(test)]
mod tests;
