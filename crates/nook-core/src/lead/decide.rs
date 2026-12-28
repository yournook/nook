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

/// How long a question of the lead keeps its program from being ended. Nobody tells for sure that a
/// question is over, and one that only seems to be open must not hold up an update for ever.
const QUESTION_LIMIT: Duration = Duration::from_hours(1);

/// What tells what the program of a lead does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Signs {
    /// Whether it has said anything through its hook.
    pub(crate) is_heard: bool,
    /// Whether its hook said that a turn began and not that it ended.
    pub(crate) in_turn: bool,
    /// Whether its screen rests, as that of one that waits for the user.
    pub(crate) rests: bool,
    /// For how long it has needed the answer to a question, if its hook said that it does and nothing
    /// has shown since that this is over.
    pub(crate) asks_for: Option<Duration>,
}

/// What the program of a lead does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Does {
    /// It is done, and waits for the next message.
    Waits,
    /// It is in the middle of an answer and needs the person for that, such as for a permission.
    Asks {
        /// Whether it has done so for [`QUESTION_LIMIT`].
        is_long: bool,
    },
    Works,
}

impl Does {
    /// Whether it is in the middle of an answer for which its program has to go on.
    pub(crate) fn holds_up(self) -> bool {
        matches!(self, Self::Works | Self::Asks { is_long: false })
    }
}

/// What the program of a lead does, as far as the `signs` tell. Its hook says nothing of a turn that
/// the person breaks off or that fails, so a screen that rests means that it is over. Of a program
/// that was never heard, only the screen tells.
pub(crate) fn does(signs: Signs) -> Does {
    let Signs {
        is_heard,
        in_turn,
        rests,
        asks_for,
    } = signs;
    if let Some(time) = asks_for {
        let is_long = time >= QUESTION_LIMIT;
        Does::Asks { is_long }
    } else if !rests && (in_turn || !is_heard) {
        Does::Works
    } else {
        Does::Waits
    }
}

/// What a person sees of a lead whose program `does` this, or that has answered while nobody was
/// there.
pub(crate) fn state(does: Does, is_answered: bool) -> LeadState {
    match (does, is_answered) {
        (Does::Works, _) => LeadState::Working,
        (Does::Asks { .. }, _) => LeadState::Asking,
        (Does::Waits, true) => LeadState::Answered,
        (Does::Waits, false) => LeadState::Waiting,
    }
}

/// Whether a program with this number of `clients` ends now because nobody is there. The last one
/// left it `since`, and it goes on for `limit` without one.
pub(crate) fn is_idle(clients: usize, does: Does, since: Duration, limit: Duration) -> bool {
    clients == 0 && !does.holds_up() && since >= limit
}

/// How the program of a lead ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ending {
    /// Nook ended it, perhaps in the middle of an answer. The sentence `why` says for what.
    Stopped { why: String, worked: bool },
    /// It ended with the daemon, perhaps in the middle of an answer.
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
            Self::Stopped { why, worked: true } => {
                Some(format!("{why} Its last answer is not complete."))
            }
            Self::Stopped { why, worked: false } => Some(why.clone()),
            Self::WithDaemon { worked: true } => Some(
                "The daemon of Nook stopped before the lead was done, so its last answer is not \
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
