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

use nook_agent::chat::{CallKey, Chat};
use nook_agent::{Asking, Message, Said};
use nook_protocol::chat::{Asked, ChatNow, Reply, Turn};
use tokio::sync::{oneshot, watch};
use tokio::task::JoinSet;

use crate::Error;
use crate::records::activity::Watch;
use crate::records::turn::is_within;
use crate::run::operation::new_uuid;
use crate::system::environment::Environment;

use asking::Record;
use proof::{Claims, Proof};

pub use asking::AsksPerson;
pub use follow::Follower;

mod asking;
mod entries;
mod follow;
mod proof;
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
    /// What the agent named since then, where no record can be yet.
    named: Option<PathBuf>,
    phase: Phase,
    /// Since when nobody knows what the terminal shows. It counts after [`SAYS_WITHIN`].
    doubted_since: Option<SystemTime>,
    /// The oldest first, which is the one that the terminal shows.
    open: Vec<Open>,
    /// The questions whose answers the record has not confirmed. The terminal may still show them.
    unproven: Vec<String>,
    claims: Claims,
    /// Each waits for what became of a question after nobody else does.
    watching_records: JoinSet<()>,
    /// How many people look at the terminal.
    watching: usize,
    /// How many questions the terminal got to show.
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
    /// Claude Code shows what a subagent asks in the terminal only once its hook has ended.
    is_hidden: bool,
    key: CallKey,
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
        if let Some(named) = &message.transcript {
            self.state().named = Some(named.clone());
        }
        let mut state = self.state();
        state.hear(&message.said);
        drop(state);
        self.changed();
    }

    /// The agent chose the path, and what is in the file is shown to the person, also on another
    /// device.
    fn check(&self, named: &Path) -> Option<PathBuf> {
        let records = self.state().records.clone()?;
        // Claude Code makes the file of a new conversation later than it names it, and the folder
        // too if it is the first one there.
        let parent = named.parent()?.canonicalize().ok()?;
        let record = parent.join(named.file_name()?);
        let is_link = record.symlink_metadata().is_ok_and(|it| it.is_symlink());
        let is_there = parent.starts_with(records.canonicalize().ok()?);
        (is_there && !is_link).then_some(record)
    }

    /// The question is open until the returned value is dropped or a person has answered it. This
    /// blocks.
    ///
    /// `transcript` is that of [`Message`].
    pub(crate) fn ask(
        &self,
        asking: Asking,
        transcript: Option<&Path>,
    ) -> Result<AsksPerson, Error> {
        let Asking {
            question,
            key,
            subagent,
        } = asking;
        let id = new_uuid().map_err(|error| Error::failed("could not make an ID", error))?;
        let (reply, replied) = oneshot::channel();
        let read = self.chat().ok_or(Error::NoChat)?.read;
        let record = match &subagent {
            Some(_) => transcript.and_then(|named| self.check(named)),
            None => self.record(),
        };
        let record = record.map(|path| Record {
            len: path.metadata().map_or(0, |it| it.len()),
            path,
            read,
        });
        let mut state = self.state();
        let is_hidden = subagent.is_some();
        if !is_hidden {
            state.asked += 1;
            state.doubted_since = None;
        }
        let proof = Proof::new(&id, record.clone(), key.clone(), &state.claims);
        state.open.push(Open {
            shown: Asked {
                id: id.clone(),
                can_answer: true,
                subagent,
                question,
            },
            is_hidden,
            key,
            record,
            reply,
        });
        drop(state);
        self.changed();
        Ok(AsksPerson::new(self.clone(), id, replied, proof, is_hidden))
    }

    fn close(&self, id: &str) {
        let mut state = self.state();
        state.open.retain(|open| open.shown.id != id);
        state.claims.asks_no_more(id);
        drop(state);
        self.changed();
    }

    /// Somebody presses a key in the terminal. Returns whether that goes to a question, and not
    /// into the field for texts.
    pub(crate) fn pressed(&self) -> bool {
        let mut state = self.state();
        let mut asks = false;
        for open in state.open.iter_mut().filter(|open| !open.is_hidden) {
            open.shown.can_answer = false;
            asks = true;
        }
        drop(state);
        if asks {
            self.changed();
        }
        asks
    }

    /// Until the returned value is dropped, somebody looks at the terminal.
    pub(crate) fn watch_terminal(&self) -> WatchesTerminal {
        self.state().watching += 1;
        self.changed();
        WatchesTerminal(self.clone())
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

    /// How many questions the terminal got to show so far.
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

    /// Whether the agent is in a turn, and a break would end that and not answer a question.
    pub(crate) fn can_break_off(&self) -> bool {
        let state = self.state();
        let asks = state.open.iter().any(|open| !open.is_hidden);
        let works = matches!(
            state.phase,
            Phase::Working { .. } | Phase::Ready { prompts: 1.. }
        );
        !asks && works
    }

    /// Waits until `is_it` is true of this after something changed.
    pub(crate) async fn until(&self, is_it: impl Fn(&Self) -> bool) {
        let mut changes = self.changes();
        while !is_it(self) {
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

    /// For a text that nook types. Unlike [`Talk::turn`], this does not wait to see whether a doubt
    /// is one, and an agent between two turns is ready.
    pub(crate) fn sure_turn(&self, watch: &Watch) -> Turn {
        let turn = self.turn(watch);
        if self.state().doubted_since.is_some() {
            return Turn::Unclear;
        }
        match turn {
            Turn::Working if !self.is_in_turn() => Turn::Ready,
            turn => turn,
        }
    }

    /// False between two turns too.
    pub(crate) fn is_in_turn(&self) -> bool {
        matches!(self.state().phase, Phase::Working { .. })
    }

    pub(crate) fn now(&self, watch: &Watch, recording: &str) -> ChatNow {
        ChatNow {
            recording: recording.to_owned(),
            turn: self.turn(watch),
            has_unsent_text: watch.has_unsent_text(),
        }
    }

    /// This looks where the record is as long as it is not there.
    fn record(&self) -> Option<PathBuf> {
        let named = self.state().named.take();
        if let Some(named) = named {
            let record = self.check(&named);
            let mut state = self.state();
            match record {
                Some(record) => state.record = Some(record),
                // The agent can have named another one meanwhile.
                None => {
                    state.named.get_or_insert(named);
                }
            }
        }
        self.state().record.clone()
    }

    fn changed(&self) {
        self.0.changed.send_replace(());
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug)]
pub(crate) struct WatchesTerminal(Talk);

impl Drop for WatchesTerminal {
    fn drop(&mut self) {
        self.0.state().watching -= 1;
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
                    Phase::Working { prompts } | Phase::Ready { prompts } if !is_broken_off => {
                        let prompts = prompts.saturating_sub(1);
                        Phase::Ready { prompts }
                    }
                    _ => Phase::Ready { prompts: 0 },
                };
                // No dialog of the turn is left.
                self.unproven.clear();
                if *is_broken_off {
                    self.restored = self.prompts.back().cloned();
                }
            }
            Said::Asks { .. } | Said::Ended { .. } | Said::AsksPerson(_) => return,
        }
        self.doubted_since = None;
    }

    /// `rests` is whether the screen has not moved for long.
    fn turn(&self, rests: bool, now: SystemTime) -> Turn {
        // The person can answer another one than the terminal shows, which has an ID too.
        let can_answer = self.open.iter().find(|open| open.shown.can_answer);
        if let Some(open) = can_answer.or(self.open.first()) {
            return Turn::Asks(Box::new(open.shown.clone()));
        }
        let is_doubted = self.doubted_since.is_some();
        if !self.unproven.is_empty()
            || is_doubted && !is_within(self.doubted_since, SAYS_WITHIN, now)
        {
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
