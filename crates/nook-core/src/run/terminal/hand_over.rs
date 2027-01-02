//! Hands a text to an agent that runs, for a person or for another agent, so that it surely gets
//! the whole text once, or nobody is told that it did.
//!
//! A terminal says nothing about what it does with its input. So a text is typed only while nook
//! knows that the field for it is empty and no question is open, and while the screen shows that
//! field and no dialog, in one piece between what others type. It counts only once the agent itself
//! says that it got a prompt with it.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use nook_agent::chat::Look;
use nook_protocol::chat::{TextOutcome, Turn};
use nook_protocol::terminal::is_farewell;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, timeout};

use super::{Host, Input, SURE_WITHIN, Submitted, Terminal, takes_text};
use crate::Error;

/// The agent tells of a prompt also while it works, within less time.
const TAKEN_WITHIN: Duration = Duration::from_secs(5);

/// A longer text belongs into a file.
const TEXT_LIMIT: usize = 100_000;

const KEPT: usize = 16;

/// The texts of one run. A clone is the same.
#[derive(Debug, Clone, Default)]
pub(super) struct Handed(Arc<Shared>);

#[derive(Debug, Default)]
struct Shared {
    /// Held by the one that is being handed over.
    alone: tokio::sync::Mutex<()>,
    /// With their IDs, and `None` as long as the outcome is not known. The newest last.
    texts: Mutex<VecDeque<(String, watch::Receiver<Option<TextOutcome>>)>>,
}

/// A text that waits for its turn to be typed.
#[derive(Debug)]
pub(super) struct Waits {
    text: String,
    /// Whether to erase what is in the field.
    erase: bool,
    refused: oneshot::Sender<TextOutcome>,
}

impl Handed {
    pub(super) fn is_busy(&self) -> bool {
        self.0.alone.try_lock().is_err()
    }

    fn forget(&self, id: &str) {
        self.texts().retain(|(known, _)| known != id);
    }

    fn texts(
        &self,
    ) -> std::sync::MutexGuard<'_, VecDeque<(String, watch::Receiver<Option<TextOutcome>>)>> {
        self.0.texts.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Terminal {
    /// `recording` is the program that the text is for. The same `id` again is the same text, which
    /// is not typed again unless it was refused. It goes on also if nobody waits for the outcome.
    pub(crate) async fn hand_over(
        &self,
        recording: &str,
        id: String,
        text: &str,
        erase: bool,
    ) -> Result<TextOutcome, Error> {
        let chat = self.talk.chat().ok_or(Error::NoChat)?;
        if recording != &*self.recording {
            // The IDs of its texts ended with that program.
            return Ok(TextOutcome::OtherProgram);
        }
        let text = plain(text);
        if text.is_empty() {
            return Err(Error::other("there is no text to send"));
        }
        if text.len() > TEXT_LIMIT {
            return Err(Error::other(format!(
                "the text has more than {TEXT_LIMIT} bytes; put it into a file, and send the agent \
                 the path of the file"
            )));
        }
        if text.starts_with(chat.commands) || is_farewell(text.as_bytes()) {
            return Ok(TextOutcome::Command);
        }
        let mut outcome = {
            let mut texts = self.handed.texts();
            let known = texts.iter().find(|(known, _)| *known == id);
            if let Some((_, outcome)) = known {
                outcome.clone()
            } else {
                let (tell, outcome) = watch::channel(None);
                texts.push_back((id.clone(), outcome.clone()));
                if texts.len() > KEPT {
                    texts.pop_front();
                }
                let this = self.clone();
                tokio::spawn(async move {
                    let outcome = this.type_and_prove(text, erase).await;
                    if !matches!(outcome, TextOutcome::Taken | TextOutcome::NotTaken) {
                        this.handed.forget(&id);
                    }
                    tell.send_replace(Some(outcome));
                });
                outcome
            }
        };
        let told = outcome.wait_for(Option::is_some).await;
        Ok(told
            .ok()
            .and_then(|told| *told)
            .unwrap_or(TextOutcome::NotTaken))
    }

    async fn type_and_prove(&self, text: String, erase: bool) -> TextOutcome {
        let _alone = self.handed.0.alone.lock().await;
        let wanted = without_space(&text);
        let before = self.talk.heard();
        let (refused, mut refusal) = oneshot::channel();
        let (told, mut entered) = mpsc::unbounded_channel();
        let waits = Waits {
            text,
            erase,
            refused,
        };
        let of = Submitted {
            told,
            is_entered: false,
            is_handed_over: true,
            sure_by: Instant::now() + SURE_WITHIN,
        };
        // The session has ended if this fails.
        let _ = self.input.send(Input::HandedOver(waits, of)).await;
        if entered.recv().await != Some(true) {
            return refusal.try_recv().unwrap_or(TextOutcome::NotTaken);
        }
        // The agent changes the spaces at the ends of rows, and can put several texts into one
        // prompt.
        let has_it = |prompt: &str| without_space(prompt).contains(&wanted);
        match timeout(TAKEN_WITHIN, self.talk.until_heard(before, has_it)).await {
            Ok(()) => TextOutcome::Taken,
            Err(_) => TextOutcome::NotTaken,
        }
    }
}

impl Waits {
    pub(super) fn refuse(self, outcome: TextOutcome) {
        let _ = self.refused.send(outcome);
    }

    /// What to type now, when nobody else can type anything between, or why nothing.
    pub(super) fn keys(&self, host: &Host, look: Look) -> Result<Vec<u8>, TextOutcome> {
        let Host { talk, watch, .. } = host;
        let turn = talk.sure_turn(watch);
        if matches!(turn, Turn::Asks(_)) {
            return Err(TextOutcome::Asks);
        }
        if !takes_text(&turn, look) {
            return Err(TextOutcome::Unclear);
        }
        let chat = talk.chat().ok_or(TextOutcome::Unclear)?;
        let unsent = watch.unsent_text();
        if !unsent.is_empty() && !self.erase {
            return Err(TextOutcome::Unsent);
        }
        // The agent put that there itself, and the person has sent it before.
        let restored = talk.restored().unwrap_or_default();
        let mut keys = Vec::new();
        if !unsent.is_empty() || !restored.is_empty() {
            keys = (chat.erase)(rows(&unsent) + rows(restored.as_bytes()));
        }
        keys.extend((chat.keys)(&self.text));
        Ok(keys)
    }
}

/// Rather too many: a long row can be shown as several.
fn rows(text: &[u8]) -> usize {
    const NARROW: usize = 20;
    const MOST: usize = 500;
    let lines = text.split(|&byte| byte == b'\n').count();
    (lines + text.len() / NARROW).min(MOST)
}

/// Only what a person can type as a text. An escape sequence could press a key.
fn plain(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let is_text = |char: &char| !char.is_control() || matches!(char, '\n' | '\t');
    let text: String = text.chars().filter(is_text).collect();
    text.trim().to_owned()
}

fn without_space(text: &str) -> String {
    text.split_whitespace().collect()
}

#[cfg(test)]
mod tests;
