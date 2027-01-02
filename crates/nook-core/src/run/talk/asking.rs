//! What an agent asks its person, until somebody answers.
//!
//! An answer allows the agent to do something. So it is for one question alone, it is used once,
//! and only the record of the agent proves that the agent took it
//! (`docs/security-model.md#an-answer-in-a-conversation`).

use std::collections::HashSet;
use std::future::pending;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use nook_agent::chat::Noted;
use nook_protocol::chat::{AnswerOutcome, Reply};
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout};

use super::Talk;
use super::record::{LOOK_AGAIN, Tail};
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
        let open = {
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
            state.open.remove(at)
        };
        self.changed();
        if open.reply.send(reply).is_err() {
            return Ok(AnswerOutcome::AlreadyAnswered);
        }
        let mut proof = Proof::new(open.record, open.key);
        if timeout(TAKEN_WITHIN, proof.seen()).await.is_ok() {
            return Ok(AnswerOutcome::Taken);
        }
        // The terminal may still show the question.
        self.state().doubted_since = Some(SystemTime::UNIX_EPOCH);
        self.changed();
        Ok(AnswerOutcome::NotTaken)
    }
}

/// For the program that the agent runs to ask. To drop it is to ask no more.
#[derive(Debug)]
pub struct AsksPerson {
    talk: Talk,
    id: String,
    replied: oneshot::Receiver<Reply>,
    proof: Proof,
}

impl AsksPerson {
    pub(super) fn new(
        talk: Talk,
        id: String,
        replied: oneshot::Receiver<Reply>,
        record: Option<Record>,
        key: String,
    ) -> Self {
        Self {
            talk,
            id,
            replied,
            proof: Proof::new(record, key),
        }
    }

    /// `None` if somebody answered in the terminal.
    pub(crate) async fn reply(&mut self) -> Option<Reply> {
        tokio::select! {
            biased;
            reply = &mut self.replied => reply.ok(),
            () = self.proof.seen() => None,
        }
    }
}

impl Drop for AsksPerson {
    fn drop(&mut self) {
        self.talk.close(&self.id);
    }
}

/// Finds in the record that the agent goes on with what it asked about.
#[derive(Debug)]
struct Proof {
    /// `None` if the agent has named no record. Then there is never a proof.
    record: Option<(Tail, Record)>,
    key: String,
    /// The calls that could be the one that it asked about.
    calls: HashSet<String>,
}

impl Proof {
    fn new(record: Option<Record>, key: String) -> Self {
        Self {
            record: record.map(|it| (Tail::around(it.path.clone(), it.len), it)),
            key,
            calls: HashSet::new(),
        }
    }

    async fn seen(&mut self) {
        let Some((mut tail, record)) = self.record.take() else {
            return pending().await;
        };
        loop {
            let news = tail.read_new().await;
            for line in news.lines {
                let noted = line.text.map_or_else(Vec::new, |text| (record.read)(&text));
                let is_new = line.end > record.len;
                if noted.into_iter().any(|it| self.takes(it, is_new)) {
                    return;
                }
            }
            if !news.goes_on {
                sleep(LOOK_AGAIN).await;
            }
        }
    }

    /// It can do the same again, so what it did before it asked proves nothing.
    fn takes(&mut self, noted: Noted, is_new: bool) -> bool {
        match noted {
            Noted::Calls { id, call, .. } => {
                if call.key == self.key {
                    self.calls.insert(id);
                }
                false
            }
            Noted::Begins { key } => is_new && key == self.key,
            Noted::Ends { id, .. } => self.calls.remove(&id) && is_new,
            Noted::Person { .. } | Noted::Agent { .. } | Noted::Unknown { .. } => false,
        }
    }
}

#[cfg(test)]
mod tests;
