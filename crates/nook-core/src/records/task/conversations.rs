//! [`resume`](crate::run::resume) goes on in these conversations.

use std::path::PathBuf;

use nook_agent::Kind;
use nook_protocol::event::{AccountUsed, SessionReported};

pub(crate) const ANEW: &str = "; retry the task in a new conversation?";

pub(crate) const AGAIN: &str = ": remove the variable and resume the task again";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    pub(crate) agent: String,
    pub(crate) kind: Option<Kind>,
    pub(crate) session: String,
    pub(crate) transcript: Option<PathBuf>,
    /// No other account can go on in the conversation. `None` is the one that every agent finds by
    /// itself.
    pub(crate) account: Option<AccountUsed>,
}

#[derive(Debug, Default)]
pub(crate) struct Conversations {
    /// That of the last run whose agent started, if its ID is known.
    last: Option<Conversation>,
    before: Option<Conversation>,
}

impl Conversations {
    /// The agent goes on in the last conversation if it `resumes`.
    pub(crate) fn begin(&mut self, resumes: bool) {
        self.before.clone_from(&self.last);
        if !resumes {
            self.last = None;
        }
    }

    pub(crate) fn report(
        &mut self,
        agent: String,
        kind: Option<Kind>,
        account: Option<AccountUsed>,
        reported: SessionReported,
    ) {
        self.last = Some(Conversation {
            agent,
            kind,
            session: reported.session,
            transcript: reported.transcript,
            account,
        });
    }

    /// Nothing happened in the last one, so the one before it counts again.
    pub(crate) fn go_back(&mut self) {
        self.last = self.before.take();
    }

    pub(crate) fn last(&self) -> Option<&Conversation> {
        self.last.as_ref()
    }
}

/// Keeps only the reason in what [`is_gone`](crate::run::resume::is_gone) says, for a new
/// conversation that began without that question.
pub(crate) fn without_question(asks: &str) -> &str {
    let why = asks.strip_suffix(ANEW).unwrap_or(asks);
    without_advice(why)
}

fn without_advice(asks: &str) -> &str {
    asks.split_once(AGAIN).map_or(asks, |(why, _)| why)
}
