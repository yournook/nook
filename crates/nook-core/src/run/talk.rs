//! What nook knows of a conversation besides the screen of the agent: whose turn it is, what the
//! agent asks, and which texts it got.
//!
//! The agent says all of it itself, with its hooks and in its record, see `docs/agent-behavior.md`,
//! section 1.14. It can be wrong or late, so nook says that it does not know whenever the terminal
//! could show something else. A wrong guess would type a text into a menu.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use nook_agent::chat::Chat;
use nook_agent::{Message, Said};
use nook_protocol::chat::{Asked, ChatNow, Question, Reply, Turn};
use tokio::sync::{oneshot, watch};

use crate::Error;
use crate::records::activity::Watch;
use crate::records::turn::is_within;
use crate::run::operation::new_uuid;
use crate::system::environment::Environment;

use asking::Record;

pub use asking::AsksPerson;
pub use follow::Follower;

mod asking;
mod entries;
mod follow;
mod record;

/// The agent says within less time that it got what was sent in its terminal.
const SAYS_WITHIN: Duration = Duration::from_secs(1);

const KEPT_PROMPTS: usize = 16;

/// Of one run of an agent. A clone is the same one.
#[derive(Debug, Clone, Default)]
pub(crate) struct Talk(Arc<Shared>);

#[derive(Debug, Default)]
struct Shared {
    state: Mutex<State>,
    changed: watch::Sender<()>,
}

#[derive(Debug, Default)]
struct State {
    chat: Option<Chat>,
    /// Where its records are, without symbolic links.
    records: Option<PathBuf>,
    /// The record of the conversation. It is below `records`.
    record: Option<PathBuf>,
    phase: Phase,
    /// Since when nobody knows what the terminal shows. It counts after [`SAYS_WITHIN`].
    doubted_since: Option<SystemTime>,
    /// The oldest first, which is the one that the terminal shows.
    open: Vec<Open>,
    /// How many questions there were.
    asked: u64,
    /// The newest last.
    prompts: VecDeque<String>,
    /// How many prompts there were.
    heard: u64,
    /// What the agent put back into its field when it was broken off.
    restored: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Starting,
    /// It ends as many turns as it got prompts, unless it takes several into one.
    Working {
        prompts: u32,
    },
    Ready {
        prompts: u32,
    },
}

#[derive(Debug)]
struct Open {
    shown: Asked,
    key: String,
    record: Option<Record>,
    reply: oneshot::Sender<Reply>,
}

impl Talk {
    /// Before the agent starts, with what it runs with.
    pub(crate) fn begin(&self, chat: Option<Chat>, environment: &Environment) {
        let records = chat.and_then(|chat| (chat.records)(environment.variables()));
        let mut state = self.state();
        state.chat = chat;
        state.records = records;
    }

    pub(crate) fn chat(&self) -> Option<Chat> {
        self.state().chat
    }

    /// Waits for what changes [`Talk::now`] at once. Time changes it too.
    pub(crate) fn changes(&self) -> watch::Receiver<()> {
        self.0.changed.subscribe()
    }

    /// This blocks: it looks where the record is. What asks a person needs [`Talk::ask`] too.
    pub(crate) fn hear(&self, message: &Message) {
        let named = message.transcript.as_deref();
        let record = named.and_then(|named| self.check(named));
        let mut state = self.state();
        if let Some(record) = record {
            state.record = Some(record);
        }
        state.hear(&message.said);
        drop(state);
        self.changed();
    }

    /// The agent chose the path, and what is in the file is shown to the person, also on another
    /// device.
    fn check(&self, named: &Path) -> Option<PathBuf> {
        let records = self.state().records.clone()?;
        // The file of a new conversation can come later than its name.
        let parent = named.parent()?.canonicalize().ok()?;
        let record = parent.join(named.file_name()?);
        let is_link = record.symlink_metadata().is_ok_and(|it| it.is_symlink());
        let is_there = parent.starts_with(records.canonicalize().ok()?);
        (is_there && !is_link).then_some(record)
    }

    /// The question is open until the returned value is dropped or a person has answered it. This
    /// blocks.
    pub(crate) fn ask(&self, question: Question, key: String) -> Result<AsksPerson, Error> {
        let id = new_uuid().map_err(|error| Error::failed("could not make an ID", error))?;
        let (reply, replied) = oneshot::channel();
        let read = self.chat().ok_or(Error::NoChat)?.read;
        let record = self.record().map(|path| Record {
            len: path.metadata().map_or(0, |it| it.len()),
            path,
            read,
        });
        let mut state = self.state();
        state.asked += 1;
        state.doubted_since = None;
        state.open.push(Open {
            shown: Asked {
                id: id.clone(),
                can_answer: true,
                question,
            },
            key: key.clone(),
            record: record.clone(),
            reply,
        });
        drop(state);
        self.changed();
        Ok(AsksPerson::new(self.clone(), id, replied, record, key))
    }

    fn close(&self, id: &str) {
        self.state().open.retain(|open| open.shown.id != id);
        self.changed();
    }

    /// Somebody presses a key in the terminal. Returns whether that goes to a question, and not
    /// into the field for texts.
    pub(crate) fn pressed(&self) -> bool {
        let mut state = self.state();
        for open in &mut state.open {
            open.shown.can_answer = false;
        }
        let asks = !state.open.is_empty();
        drop(state);
        if asks {
            self.changed();
        }
        asks
    }

    /// Somebody sent a text in the terminal, which the agent now tells of, unless it did something
    /// else with it.
    pub(crate) fn sent(&self, now: SystemTime) {
        let mut state = self.state();
        state.doubted_since = Some(now);
        state.restored = None;
    }

    /// Somebody pressed what closes a menu.
    pub(crate) fn closed_menu(&self) {
        self.state().doubted_since = None;
        self.changed();
    }

    /// How many questions there were so far.
    pub(crate) fn asked(&self) -> u64 {
        self.state().asked
    }

    pub(crate) fn heard(&self) -> u64 {
        self.state().heard
    }

    /// Waits until `is_it` finds a prompt that came after the first `before`.
    pub(crate) async fn until_heard(&self, before: u64, is_it: impl Fn(&str) -> bool) {
        let mut changes = self.changes();
        loop {
            {
                let state = self.state();
                let new = usize::try_from(state.heard - before).unwrap_or(usize::MAX);
                if state.prompts.iter().rev().take(new).any(|it| is_it(it)) {
                    return;
                }
            }
            // The sender is in `self`.
            let _ = changes.changed().await;
        }
    }

    pub(crate) fn restored(&self) -> Option<String> {
        self.state().restored.clone()
    }

    pub(crate) fn turn(&self, watch: &Watch) -> Turn {
        let rests = watch.activity().is_some_and(|it| it.waits_for_user);
        self.state().turn(rests, SystemTime::now())
    }

    pub(crate) fn now(&self, watch: &Watch) -> ChatNow {
        ChatNow {
            turn: self.turn(watch),
            has_unsent_text: watch.has_unsent_text(),
        }
    }

    fn record(&self) -> Option<PathBuf> {
        self.state().record.clone()
    }

    fn changed(&self) {
        self.0.changed.send_replace(());
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn hear(&mut self, said: &Said) {
        match said {
            Said::Started => {
                // A conversation also starts again while the agent works, to make it shorter.
                if self.phase == Phase::Starting {
                    self.phase = Phase::Ready { prompts: 0 };
                }
            }
            Said::Prompted { text } => {
                let before = match self.phase {
                    Phase::Working { prompts } => prompts,
                    Phase::Starting | Phase::Ready { .. } => 0,
                };
                self.phase = Phase::Working {
                    prompts: before + 1,
                };
                self.heard += 1;
                self.prompts.push_back(text.clone());
                if self.prompts.len() > KEPT_PROMPTS {
                    self.prompts.pop_front();
                }
            }
            Said::TurnEnded { is_broken_off } => {
                self.phase = match self.phase {
                    Phase::Working { prompts } if !is_broken_off => Phase::Ready {
                        prompts: prompts - 1,
                    },
                    _ => Phase::Ready { prompts: 0 },
                };
                if *is_broken_off {
                    self.restored = self.prompts.back().cloned();
                }
            }
            Said::Asks { .. } | Said::Ended { .. } | Said::AsksPerson { .. } => return,
        }
        self.doubted_since = None;
    }

    /// `rests` is whether the screen has not moved for long.
    fn turn(&self, rests: bool, now: SystemTime) -> Turn {
        if let Some(open) = self.open.first() {
            return Turn::Asks(Box::new(open.shown.clone()));
        }
        let is_doubted = self.doubted_since.is_some();
        if is_doubted && !is_within(self.doubted_since, SAYS_WITHIN, now) {
            return Turn::Unclear;
        }
        match self.phase {
            // An agent that works moves its screen, so this is a question without a hook.
            Phase::Starting | Phase::Working { .. } if rests => Turn::Unclear,
            Phase::Starting => Turn::Starting,
            Phase::Working { .. } => Turn::Working,
            // The next of its prompts, which it does not tell of again.
            Phase::Ready { prompts: 1.. } if !rests => Turn::Working,
            Phase::Ready { .. } => Turn::Ready,
        }
    }
}

#[cfg(test)]
pub(crate) mod fixture;
#[cfg(test)]
mod tests;
