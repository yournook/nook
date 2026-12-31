use std::time::{Duration, SystemTime};

use nook_agent::Kind;
use serde::{Deserialize, Serialize};

use crate::account::{AccountId, AccountKey};
use crate::event::unix_millis;

pub use nook_agent::{Limit, LimitKind, ReachedLimit, Report};

/// Several agents can use up much of the 5 hours in this time, but a few failures in a row do not
/// take the numbers away.
const TRUE_FOR: Duration = Duration::from_mins(30);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub kind: Kind,
    /// `None` for the one that every agent finds by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountId>,
    /// Before the first answer, this is `true` only once an agent that can tell its usage was
    /// found.
    pub asking: bool,
    /// `None` before the first answer.
    pub answer: Option<Answer>,
}

impl Usage {
    /// Before anybody has looked for an agent to ask.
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

    /// `None` if they are too old by `now` to be true.
    #[must_use]
    pub fn numbers(&self, now: SystemTime) -> Option<(SystemTime, &Report)> {
        // If the clock was set back, nobody knows how old they are.
        self.last_told()
            .filter(|(at, _)| now.duration_since(*at).unwrap_or_default() < TRUE_FOR)
    }

    /// However old they are.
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    #[serde(flatten)]
    pub finding: Finding,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "finding", rename_all = "snake_case")]
pub enum Finding {
    Reported(Report),
    Unavailable {
        /// In a sentence for a person.
        reason: String,
        /// What the agent told the last time before that.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        earlier: Option<Earlier>,
    },
    /// No project has an agent of this kind that can tell it, so nothing was asked.
    NotUsed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Earlier {
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    pub report: Report,
}

#[cfg(test)]
mod tests;
