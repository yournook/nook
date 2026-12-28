//! What Nook decides about a lead, from what it knows by then.

use std::time::Duration;

use super::protocol::LeadState;
use super::record::Talk;
use crate::Error;
use crate::config::Agent;

/// Which of the `agents` is the lead of their project: the first that can be one, so the default
/// agent if that can. An agent can if it takes in what Nook tells it with a message.
///
/// # Errors
///
/// Fails if none can.
pub(crate) fn choose(agents: &[Agent]) -> Result<&Agent, Error> {
    let can_lead = |agent: &&Agent| {
        let hook = agent.kind.and_then(|kind| kind.hook());
        hook.is_some_and(|hook| hook.tell_more.is_some())
    };
    agents.iter().find(can_lead).ok_or_else(|| {
        Error::other(
            "no agent of this project can be its lead, because only Claude Code can for now: add \
             an [[agent]] with kind = \"claude-code\" to ~/.nook/nook.toml for every project, or to \
             the nook.toml of this repository and commit that to the default branch",
        )
    })
}

/// Whether an agent can go on in its last conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GoesOn {
    Yes,
    /// It never can, for this reason.
    Never(String),
    /// Nobody can tell now, for this reason, or it can in a moment.
    NotNow(String),
}

/// How a talk begins if no program runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Begin {
    /// In a new conversation. There is a reason if the last one cannot go on.
    Anew(Option<String>),
    /// In the last conversation, in which nothing was said yet.
    Again,
    /// In the last conversation, with what was said there.
    Resumed,
}

/// How a talk begins after the `last` one, if there was one. `goes_on` says whether that can go on.
///
/// # Errors
///
/// Fails with the reason if that cannot be known now, so that no conversation is given up for that.
pub(crate) fn begin(
    last: Option<&Talk>,
    goes_on: impl FnOnce(&Talk) -> GoesOn,
) -> Result<Begin, String> {
    let Some(last) = last else {
        return Ok(Begin::Anew(None));
    };
    if last.lost.is_some() {
        return Ok(Begin::Anew(last.lost.clone()));
    }
    if !last.has_message {
        return Ok(Begin::Again);
    }
    match goes_on(last) {
        GoesOn::Yes => Ok(Begin::Resumed),
        GoesOn::Never(why) => Ok(Begin::Anew(Some(why))),
        GoesOn::NotNow(why) => Err(why),
    }
}

/// The number of a new conversation after the `last` one of the record, if the next free directory
/// has the number `free`. The record can be gone while the directories are not.
pub(crate) fn next_number(last: u32, free: u32) -> u32 {
    free.max(last + 1)
}

/// What tells whether the program of a lead works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Signs {
    /// Whether it has said anything through its hook.
    pub(crate) is_heard: bool,
    /// Whether its hook said that a turn began and not that it ended.
    pub(crate) in_turn: bool,
    /// Whether its screen says that it waits for the user.
    pub(crate) waits: bool,
}

/// Whether the program of a lead works, as far as the `signs` tell. Its hook says nothing of a turn
/// that the person breaks off, but its screen rests then. Of a program that was never heard, only
/// the screen tells.
pub(crate) fn works(signs: Signs) -> bool {
    !signs.waits && (signs.in_turn || !signs.is_heard)
}

/// What a person sees of a lead that `works`, or that has answered while nobody was there.
pub(crate) fn state(works: bool, is_answered: bool) -> LeadState {
    match (works, is_answered) {
        (true, _) => LeadState::Working,
        (false, true) => LeadState::Answered,
        (false, false) => LeadState::Waiting,
    }
}

/// Whether a program with this number of `clients` ends now because nobody is there. The last one
/// left it `since`, and it goes on for `limit` without one.
pub(crate) fn is_idle(clients: usize, works: bool, since: Duration, limit: Duration) -> bool {
    clients == 0 && !works && since >= limit
}

/// How the program of a lead ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ending {
    /// Nook ended it. This sentence says why.
    Stopped(String),
    /// It ended with the daemon, perhaps while it worked.
    WithDaemon { worked: bool },
    /// It ended by itself. If it failed, this says how, such as `exited with code 1`.
    Itself { failure: Option<String> },
}

impl Ending {
    /// Whether it ended by itself and failed.
    pub(crate) fn has_failed(&self) -> bool {
        matches!(self, Self::Itself { failure: Some(_) })
    }

    /// What a person has to know about it, unless they ended it themselves.
    pub(crate) fn sentence(&self) -> Option<String> {
        match self {
            Self::Stopped(why) => Some(why.clone()),
            Self::WithDaemon { worked: true } => Some(
                "The daemon of Nook stopped while the lead worked, so its last answer is not \
                 complete."
                    .to_owned(),
            ),
            Self::WithDaemon { worked: false } => {
                Some("The program of the lead ended with the daemon of Nook.".to_owned())
            }
            Self::Itself { failure } => {
                { failure.as_ref() }.map(|how| format!("The program of the lead {how}."))
            }
        }
    }
}

#[cfg(test)]
mod tests;
