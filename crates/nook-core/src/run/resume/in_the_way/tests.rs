use std::fs;
use std::os::unix::fs::symlink;

use nook_test_support::TempHome;

use super::{ask_about, why_not};
use crate::records::config::Agent;
use crate::records::config::event::samples::sample_config;
use crate::records::task::conversations::Conversation;
use crate::run::account::Obstacle;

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
