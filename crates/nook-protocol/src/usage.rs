//! How much of the plan of an agent is used, as clients see it.

use std::time::{Duration, SystemTime};

use nook_agent::Kind;
use serde::{Deserialize, Serialize};

use crate::account::{AccountId, AccountKey};
use crate::event::unix_millis;

pub use nook_agent::{Limit, LimitKind, ReachedLimit, Report};

/// For how long numbers are shown. Several agents can use up much of the 5 hours in this
/// time, but a few failures in a row do not take the numbers away.
const TRUE_FOR: Duration = Duration::from_mins(30);

/// What is known of the usage of one kind of agent now, for a client that sent
/// [`Request::WatchUsage`](crate::protocol::Request::WatchUsage).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// The kind of the agent. Every account of a kind has a plan of its own.
    pub kind: Kind,
    /// The account, or `None` for the one that every agent finds by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountId>,
    /// Whether an agent is being asked. Before the first answer, this is `true` only once
    /// one that can tell it was found.
    pub asking: bool,
    /// What came of the last time it was asked, or `None` before the first answer.
    pub answer: Option<Answer>,
}

impl Usage {
    /// The usage of an account before anybody has looked for an agent to ask.
    #[must_use]
    pub fn unknown(account: impl Into<AccountKey>) -> Self {
        let AccountKey { kind, id } = account.into();
        Self {
            kind,
            account: id,
            asking: false,
            answer: None,
        }
    }

    /// The account that it is about.
    #[must_use]
    pub fn key(&self) -> AccountKey {
        AccountKey {
            kind: self.kind,
            id: self.account,
        }
    }

    /// Whether a project has an agent that is asked, as far as is known.
    #[must_use]
    pub fn is_used(&self) -> bool {
        match &self.answer {
            None => self.asking,
            Some(answer) => answer.finding != Finding::NotUsed,
        }
    }

    /// The last numbers and when the agent told them, unless they are too old by `now`
    /// to be true.
    #[must_use]
    pub fn numbers(&self, now: SystemTime) -> Option<(SystemTime, &Report)> {
        // If the clock was set back, nobody knows how old they are.
        self.last_told()
            .filter(|(at, _)| now.duration_since(*at).unwrap_or_default() < TRUE_FOR)
    }

    /// The last numbers, however old they are.
    #[must_use]
    pub fn last_told(&self) -> Option<(SystemTime, &Report)> {
        let Answer { at, finding } = self.answer.as_ref()?;
        match finding {
            Finding::Reported(report) => Some((*at, report)),
            Finding::Unavailable { earlier, .. } => {
                let Earlier { at, report } = earlier.as_ref()?;
                Some((*at, report))
            }
            Finding::NotUsed => None,
        }
    }
}

/// What came of asking once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// When that was.
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    /// What came of it.
    #[serde(flatten)]
    pub finding: Finding,
}

/// What an [`Answer`] says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "finding", rename_all = "snake_case")]
pub enum Finding {
    /// The agent told it.
    Reported(Report),
    /// It could not be found out.
    Unavailable {
        /// Why, in a sentence for a person.
        reason: String,
        /// What the agent told the last time before that, if it did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        earlier: Option<Earlier>,
    },
    /// No project has an agent of this kind that can tell it, so nothing was asked.
    NotUsed,
}

/// The numbers from before a failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Earlier {
    /// When the agent told them.
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    /// What it told.
    pub report: Report,
}

#[cfg(test)]
mod tests;
