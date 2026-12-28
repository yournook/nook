//! What people are told if the account of a conversation, or a variable that decides about the
//! login in place of it, is in the way.
//!
//! A variable can be removed again, but that helps only if the conversation is still there. So
//! Nook looks for its record as well, and promises nothing that it did not see.

use tokio::task::spawn_blocking;

use super::{Conversation, ask, look_for};
use crate::account::{Accounts, Obstacle, not_this};
use crate::config;
use crate::environment::Environment;

/// Why `agent` cannot go on in `conversation` because of `obstacle`, for a user who can still
/// decide what to do. `talks` says whether they talk to the agent. This reads the record.
pub(crate) fn why_not(
    obstacle: Obstacle,
    conversation: Option<&Conversation>,
    agent: &config::Agent,
    talks: bool,
) -> String {
    let (variable, name, is_being_removed) = match obstacle {
        Obstacle::Lasting(why) | Obstacle::Now(why) => return why,
        Obstacle::Overridden {
            variable,
            name,
            is_being_removed,
        } => (variable, name, is_being_removed),
    };
    let decides = format!(
        "decides about the login in place of the account {:?}",
        name.as_str()
    );
    match is_there(is_being_removed, conversation, agent, talks) {
        // A dialog can cut the end, so what the user can do is first.
        Ok(Ok(())) => format!(
            "its conversation goes on once the variable {variable} is removed; it {decides}"
        ),
        Ok(Err(unknown)) => format!("the variable {variable} {decides}, and {unknown}"),
        Err(gone) => gone,
    }
}

/// What the user is asked about a task whose agent was about to go on in `conversation` when
/// `obstacle` was in the way: the reason for the state of the task. `None` if that can be over in a
/// moment.
pub(super) fn ask_about(
    obstacle: Obstacle,
    conversation: &Conversation,
    agent: &config::Agent,
    talks: bool,
) -> Option<String> {
    let (why, is_being_removed) = match obstacle {
        Obstacle::Now(_) => return None,
        Obstacle::Lasting(why) => return Some(ask(why)),
        Obstacle::Overridden {
            variable,
            name,
            is_being_removed,
        } => (not_this(variable, &name), is_being_removed),
    };
    let anew = "or retry it in a new conversation";
    let asks = match is_there(is_being_removed, Some(conversation), agent, talks) {
        Ok(Ok(())) => format!("{why}; the conversation is still there{AGAIN}, {anew}"),
        Ok(Err(unknown)) => format!("{why}, and {unknown}{AGAIN} to find out, {anew}"),
        Err(gone) => ask(gone),
    };
    Some(asks)
}

/// How the advice of [`ask_about`] begins.
const AGAIN: &str = ": remove the variable and resume the task again";

/// What [`ask_about`] says, without its advice.
pub(super) fn without_advice(asks: &str) -> &str {
    asks.split_once(AGAIN).map_or(asks, |(why, _)| why)
}

/// Like [`super::is_gone`], but only what the account says, for an agent that did not start.
pub(crate) async fn stopped_by_account(
    conversation: &Conversation,
    agent: &config::Agent,
    accounts: &Accounts,
    environment: &Environment,
    talks: bool,
) -> Option<String> {
    let obstacle = accounts.lasting(conversation, environment)?;
    let (conversation, agent) = (conversation.clone(), agent.clone());
    let asks = spawn_blocking(move || ask_about(obstacle, &conversation, &agent, talks));
    asks.await.expect("reading a record does not panic")
}

/// Whether `agent` could go on in `conversation` if no variable was in the way, or why it could
/// not. The inner error says that nobody can tell now.
fn is_there(
    is_being_removed: bool,
    conversation: Option<&Conversation>,
    agent: &config::Agent,
    talks: bool,
) -> Result<Result<(), String>, String> {
    let looked = look_for(conversation, agent, talks)?;
    let unknown = match looked {
        Err(error) => format!("its record cannot be read: {error}"),
        Ok(()) if is_being_removed => "the account is being removed".to_owned(),
        Ok(()) => return Ok(Ok(())),
    };
    Ok(Err(format!(
        "it is not certain that the conversation is still there ({unknown})"
    )))
}

#[cfg(test)]
mod tests;
