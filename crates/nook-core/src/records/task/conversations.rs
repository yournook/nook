//! The conversations that the agents of a task had, and the words that ask the user about one that
//! is gone. [`resume`](crate::run::resume) goes on in them.

use std::path::PathBuf;

use nook_agent::Kind;
use nook_protocol::event::{AccountUsed, SessionReported};

/// What the user is asked about a task whose conversation is gone.
pub(crate) const ANEW: &str = "; retry the task in a new conversation?";

/// How the advice begins if a variable is [in the way](crate::run::resume::in_the_way).
pub(crate) const AGAIN: &str = ": remove the variable and resume the task again";

/// A conversation of an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    /// The name of the agent.
    pub(crate) agent: String,
    /// The kind that it had then.
    pub(crate) kind: Option<Kind>,
    /// The ID.
    pub(crate) session: String,
    /// The file in which the agent keeps it, if it named one.
    pub(crate) transcript: Option<PathBuf>,
    /// The account in which it began. No other one can go on in it. `None` for the one that every
    /// agent finds by itself.
    pub(crate) account: Option<AccountUsed>,
}

/// The conversations in the runs of a task, as far as one of them can go on.
#[derive(Debug, Default)]
pub(crate) struct Conversations {
    /// That of the last run whose agent started, if its ID is known.
    last: Option<Conversation>,
    /// The last one before that run.
    before: Option<Conversation>,
}

impl Conversations {
    /// An agent starts, which goes on in the last conversation if it `resumes`.
    pub(crate) fn begin(&mut self, resumes: bool) {
        self.before.clone_from(&self.last);
        if !resumes {
            self.last = None;
        }
    }

    /// The `agent` said which conversation it has.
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

/// The reason in what [`is_gone`](crate::run::resume::is_gone) says, without what the user is
/// asked. For a new conversation that began without that question.
pub(crate) fn without_question(asks: &str) -> &str {
    let why = asks.strip_suffix(ANEW).unwrap_or(asks);
    without_advice(why)
}

/// What the user is asked, without that advice.
fn without_advice(asks: &str) -> &str {
    asks.split_once(AGAIN).map_or(asks, |(why, _)| why)
}
