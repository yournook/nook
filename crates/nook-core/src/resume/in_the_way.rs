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
    let again = "remove the variable and resume the task again";
    let anew = "or retry it in a new conversation";
    let asks = match is_there(is_being_removed, Some(conversation), agent, talks) {
        Ok(Ok(())) => format!("{why}; the conversation is still there: {again}, {anew}"),
        Ok(Err(unknown)) => format!("{why}, and {unknown}: {again} to find out, {anew}"),
        Err(gone) => ask(gone),
    };
    Some(asks)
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
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use nook_test_support::TempHome;

    use super::{ask_about, why_not};
    use crate::account::Obstacle;
    use crate::config::Agent;
    use crate::config::event::samples::sample_config;
    use crate::resume::Conversation;

    /// What the user is told before a resume, and what they are asked after one, if a variable is in
    /// the way.
    fn told(conversation: &Conversation, is_being_removed: bool) -> [String; 2] {
        let agent = Agent {
            kind: conversation.kind,
            args: vec!["{prompt}".to_owned()],
            ..sample_config().agents.remove(0)
        };
        let agent = &agent;
        let obstacle = || Obstacle::Overridden {
            variable: "ANTHROPIC_API_KEY",
            name: "work".parse().unwrap(),
            is_being_removed,
        };
        [
            why_not(obstacle(), Some(conversation), agent, false),
            ask_about(obstacle(), conversation, agent, false).unwrap(),
        ]
    }

    #[test]
    fn a_conversation_is_promised_to_go_on_without_the_variable_only_if_it_is_seen_to_be_there() {
        let home = TempHome::new();
        let record = home.path().join("record.jsonl");
        let conversation = Conversation {
            agent: "fake".to_owned(),
            kind: Some("claude-code".parse().unwrap()),
            session: "0a218508-f669-482b-ad25-ea58910aeb76".to_owned(),
            transcript: Some(record.clone()),
            account: None,
        };
        let decides = "decides about the login in place of the account \"work\"";
        let needs = "it needs the account \"work\", but ANTHROPIC_API_KEY in its environment \
                     decides about the login";
        let again = "remove the variable and resume the task again";
        let uncertain = "it is not certain that the conversation is still there";

        // The variable is no reason anymore. To remove it would help nobody.
        for is_being_removed in [false, true] {
            let [why, asks] = told(&conversation, is_being_removed);
            let gone = "the record of its last conversation is gone: ";
            assert!(why.starts_with(gone), "{why}");
            assert_eq!(
                asks,
                format!("{why}; retry the task in a new conversation?")
            );
        }

        fs::write(&record, "{\"type\":\"user\"}\n").unwrap();
        let why = format!(
            "its conversation goes on once the variable ANTHROPIC_API_KEY is removed; it {decides}"
        );
        let asks = format!(
            "{needs}; the conversation is still there: {again}, or retry it in a new conversation"
        );
        assert_eq!(told(&conversation, false), [why, asks]);

        let is_unknown = |why: &str| {
            let unknown = format!("{uncertain} ({why})");
            [
                format!("the variable ANTHROPIC_API_KEY {decides}, and {unknown}"),
                format!(
                    "{needs}, and {unknown}: {again} to find out, or retry it in a new conversation"
                ),
            ]
        };
        let removed = is_unknown("the account is being removed");
        assert_eq!(told(&conversation, true), removed);

        // A link to itself is an error for everyone, also for root.
        fs::remove_file(&record).unwrap();
        symlink(&record, &record).unwrap();
        let error = fs::read(&record).unwrap_err();
        let unread = is_unknown(&format!("its record cannot be read: {error}"));
        assert_eq!(told(&conversation, false), unread);
    }
}
