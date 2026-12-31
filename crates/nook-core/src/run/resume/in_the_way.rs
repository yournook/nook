//! To remove a variable that decides about the login helps only if the conversation is still there.
//! So nook looks for its record as well, and promises nothing that it did not see.

use tokio::task::spawn_blocking;

use super::{ask, look_for};
use crate::records::config;
use crate::records::task::conversations::{AGAIN, Conversation};
use crate::run::account::{Accounts, Obstacle, not_this};
use crate::system::environment::Environment;

/// `talks` says whether the user talks to the agent. This reads the record.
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

/// Only what the account says, for an agent that did not start.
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

/// Whether the conversation could go on if no variable was in the way. The inner error says that
/// nobody can tell now.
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
