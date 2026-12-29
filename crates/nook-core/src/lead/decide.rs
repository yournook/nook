//! What Nook decides about a lead, from what it knows by then.

use std::time::Duration;

use super::protocol::LeadState;
use super::record::{Known, Talk};
use crate::Error;
use crate::config::Agent;
use crate::project::ProjectName;
use crate::reach::Reached;

/// The first of the `agents` whose kind can be a lead, in the order of the file.
fn first(agents: &[Agent]) -> Option<&Agent> {
    let can_be = |agent: &&Agent| agent.kind.is_some_and(|kind| kind.lead().is_some());
    agents.iter().find(can_be)
}

/// Which agent is the lead of a group: the first that can be one of those `at_home`, which are for
/// every project, else of the first of its `projects` that has one, which comes with it.
///
/// # Errors
///
/// Fails if there is none.
pub(crate) fn choose_for_group<'a>(
    at_home: &'a [Agent],
    mut projects: impl Iterator<Item = (&'a ProjectName, &'a [Agent])>,
) -> Result<(&'a Agent, Option<&'a ProjectName>), Error> {
    let at_home = first(at_home).map(|agent| (agent, None));
    let agent = at_home
        .or_else(|| projects.find_map(|(project, agents)| Some((first(agents)?, Some(project)))));
    agent.ok_or_else(|| {
        Error::other(
            "no agent can be the lead of this group, because only Claude Code and Codex can for now: \
             add an [[agent]] with kind = \"claude-code\" or \"codex\" to ~/.nook/nook.toml, or to the \
             nook.toml of one of its projects and commit that to the default branch",
        )
    })
}

/// The labels of the projects that a conversation `knows` and that its lead does not read anymore,
/// which `reads` these, or that were `gone` in between. Nobody may go on in the conversation then.
pub(crate) fn left(knows: &[Known], reads: &[Reached], gone: &[ProjectName]) -> Vec<String> {
    let is_gone =
        |known: &&Known| gone.contains(&known.name) || reads.iter().all(|it| it.name != known.name);
    let gone = knows.iter().filter(is_gone);
    gone.map(|known| known.label.clone()).collect()
}

/// Says in a clause that the projects with these `labels` have left, if there are some.
pub(crate) fn have_left(labels: &[String]) -> Option<String> {
    let have = match labels {
        [] => return None,
        [_] => "has",
        _ => "have",
    };
    Some(format!("{} {have} left its group", labels.join(", ")))
}

/// What a conversation knows with a program that starts now and `reads` these projects, if it `knew`
/// those before.
pub(crate) fn knows(knew: &[Known], reads: &[Reached]) -> Vec<Known> {
    let known = reads.iter().map(|project| {
        let before = knew.iter().find(|it| it.name == project.name);
        Known {
            name: project.name.clone(),
            label: project.label.clone(),
            has_joined: before.map_or(!knew.is_empty(), |it| it.has_joined),
        }
    });
    known.collect()
}

/// Which of the `agents` is the lead of their project: the first that can be one, so the default
/// agent if that can.
///
/// # Errors
///
/// Fails if none can.
pub(crate) fn choose(agents: &[Agent]) -> Result<&Agent, Error> {
    first(agents).ok_or_else(|| {
        Error::other(
            "no agent of this project can be its lead, because only Claude Code and Codex can for \
             now: add an [[agent]] with kind = \"claude-code\" or \"codex\" to ~/.nook/nook.toml for \
             every project, or to the nook.toml of this repository and commit that to the default \
             branch",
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

/// How long nothing happens before the program of a lead may be ended although its hook has not said
/// that the turn is over. That can be missed: Claude Code before 2.1.335 says nothing of a turn that a
/// person breaks off, and no version says that a hook of the person has refused a message. An update
/// must not wait for that for ever.
const TURN_LIMIT: Duration = Duration::from_hours(1);

/// What tells whether the program of a lead is in the middle of a turn, and what a person sees of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a fact of its own that the hook or the screen tells"
)]
pub(crate) struct Facts {
    /// Whether it has said anything through its hook.
    pub(crate) is_heard: bool,
    /// Whether its hook said that a turn began and not that it ended.
    pub(crate) began: bool,
    /// Whether its hook said that this turn was broken off, and nothing of a turn since, and the screen
    /// [has rested](crate::activity::Session::has_rested). A message that was waiting can have begun
    /// another turn, of which no hook tells.
    pub(crate) is_broken_off: bool,
    /// For how long its hook has said nothing, its screen has shown no work, and nobody pressed a key.
    pub(crate) quiet: Duration,
    /// Whether its screen looks like that of one that waits for the user. That can be wrong.
    pub(crate) rests: bool,
}

/// Whether the program of a lead is in the middle of a turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InTurn {
    No,
    /// Nobody can tell, because nothing has happened for [`TURN_LIMIT`].
    Unclear,
    /// Nook must not end it, unless a person asks for that.
    Yes,
}

/// Whether the program of a lead is in the middle of a turn. Its hook decides that, and not what its
/// screen looks like. The screen tells only where the hook says nothing: of a program that was never
/// heard, and of what comes after a turn that was broken off.
pub(crate) fn in_turn(facts: Facts) -> InTurn {
    let Facts {
        is_heard,
        began,
        is_broken_off,
        quiet,
        rests,
    } = facts;
    let is_over = if is_heard {
        !began || is_broken_off
    } else {
        rests
    };
    if is_over {
        InTurn::No
    } else if is_heard && quiet >= TURN_LIMIT {
        InTurn::Unclear
    } else {
        InTurn::Yes
    }
}

/// What a person sees of a lead whose program runs. `asks` is whether it seems to need the answer to a
/// question, and `is_answered` whether it has answered while nobody was there. This can be wrong for a
/// while, so nothing else may depend on it.
pub(crate) fn shown(facts: Facts, asks: bool, is_answered: bool) -> LeadState {
    if asks {
        LeadState::Asking
    } else if !facts.rests && (facts.began || !facts.is_heard) {
        LeadState::Working
    } else {
        at_rest(is_answered)
    }
}

/// The same for a lead that does nothing, also because no program of it runs.
pub(crate) fn at_rest(is_answered: bool) -> LeadState {
    if is_answered {
        LeadState::Answered
    } else {
        LeadState::Waiting
    }
}

/// Whether a program with this number of `clients` ends now because nobody is there. The last one
/// left it `since`, and it goes on for `limit` without one.
pub(crate) fn is_idle(clients: usize, in_turn: InTurn, since: Duration, limit: Duration) -> bool {
    clients == 0 && in_turn != InTurn::Yes && since >= limit
}

/// How many tasks and plans a lead can make for one message of the person. A text that the lead has
/// read can ask for them as well, and Nook cannot tell that apart.
pub(crate) const TASKS_PER_MESSAGE: u32 = 10;

/// Whether a lead may make another task that has `made` this many for the message of the person that
/// began its turn, if one did. Only its hook tells of a message and of the end of an answer, so it makes
/// none if Nook does not hear of the messages from it, or does not know whether it would hear of an end.
/// That is what `hears_messages` and `hears_ends` say.
///
/// # Errors
///
/// Fails with the reason for the lead if it may not.
pub(crate) fn may_make_task(
    hears_messages: bool,
    hears_ends: bool,
    made: Option<u32>,
) -> Result<(), Error> {
    match made {
        _ if !hears_messages => Err(Error::other(
            "this lead cannot make tasks, because Nook hears nothing from its hooks of a message, and \
             so cannot know that the person has sent one; tell the person that perhaps the settings \
             turn off all hooks, for example with `disableAllHooks`, or the `interactive_args` do, or \
             they have not trusted the hooks of Nook in Codex, and that they can add the task \
             themselves",
        )),
        _ if !hears_ends => Err(Error::other(
            "this lead cannot make tasks yet: a hook of Nook is not trusted in Codex, and Nook has not \
             heard from it that an answer has ended, so it cannot know whether this one still is about \
             the message of the person; ask the person to say it again after this answer, and if that \
             does not help, to trust all hooks of Nook",
        )),
        None => Err(Error::other(
            "a lead makes a task only while it answers a message of the person, and this turn is \
             over or began without one; ask the person to say again that they want the task",
        )),
        Some(made) if made >= TASKS_PER_MESSAGE => Err(Error::other(format!(
            "a lead makes at most {TASKS_PER_MESSAGE} tasks and plans for one message of the person; \
             say which ones are missing, so that they can ask for them"
        ))),
        Some(_) => Ok(()),
    }
}

/// Whether what an agent wrote can be the `prompt` of a task. A person reads it on a terminal, and it
/// becomes an argument of the program of another agent.
///
/// # Errors
///
/// Fails with the reason for the lead if it cannot.
pub(crate) fn check_prompt(prompt: &str) -> Result<(), Error> {
    // Programs in JavaScript count the byte order mark as a blank.
    let is_blank = |it: char| it.is_whitespace() || it == '\u{feff}';
    let taken_for = match prompt.trim_start_matches(is_blank).chars().next() {
        Some('-') => Some("a `-`, so the agent of the task could take it for an option"),
        Some('/') => Some("a `/`, so the agent of the task could take it for a command"),
        _ => None,
    };
    if let Some(taken_for) = taken_for {
        return Err(Error::other(format!(
            "the prompt begins with {taken_for}; begin with a sentence"
        )));
    }
    if prompt
        .chars()
        .any(|it| it.is_control() && it != '\n' && it != '\t')
    {
        return Err(Error::other(
            "the prompt has a control character in it that is no line break and no tab",
        ));
    }
    Ok(())
}

/// How the program of a lead ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ending {
    /// Nook ended it, perhaps in the middle of a turn. The sentence `why` says for what.
    Stopped { why: String, in_turn: InTurn },
    /// It ended with the daemon, perhaps in the middle of a turn.
    WithDaemon { in_turn: InTurn },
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
        let with_daemon = "The program of the lead ended with the daemon of Nook.";
        let (why, in_turn) = match self {
            Self::Stopped { why, in_turn } => (why.as_str(), in_turn),
            Self::WithDaemon {
                in_turn: InTurn::Yes,
            } => {
                let why = "The daemon of Nook stopped before the lead was done, so its last answer \
                           is not complete.";
                return Some(why.to_owned());
            }
            Self::WithDaemon { in_turn } => (with_daemon, in_turn),
            Self::Itself { failure } => {
                return { failure.as_ref() }.map(|how| format!("The program of the lead {how}."));
            }
        };
        Some(match in_turn {
            InTurn::No => why.to_owned(),
            InTurn::Unclear => format!("{why} Its last answer may not be complete."),
            InTurn::Yes => format!("{why} Its last answer is not complete."),
        })
    }
}

#[cfg(test)]
mod tests;
