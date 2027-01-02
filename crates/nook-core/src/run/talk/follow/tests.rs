use std::fs;

use nook_protocol::chat::{ChatNow, EntryKind, Turn};
use nook_protocol::protocol::{MAX_LINE_BYTES, Response};

use super::Follower;
use crate::Error;
use crate::run::talk::fixture::{Conversation, said};
use crate::run::terminal::{self, Terminal};

/// The texts of the entries of one message, with the number of the first and whether there are
/// earlier ones.
fn entries(response: &Response) -> (u64, Vec<&str>, bool) {
    let Response::ChatEntries {
        from,
        entries,
        has_earlier,
    } = response
    else {
        panic!("no entries: {response:?}");
    };
    let texts = entries.iter().map(|it| match &it.what {
        EntryKind::Person { text } | EntryKind::Agent { text } => &text[..],
        other => panic!("no text: {other:?}"),
    });
    let texts = texts.collect();
    (*from, texts, *has_earlier)
}

fn now(terminal: &Terminal, turn: Turn) -> Response {
    let has_unsent_text = false;
    Response::ChatNow(ChatNow {
        recording: terminal.chat_now().recording,
        turn,
        has_unsent_text,
    })
}

#[tokio::test(start_paused = true)]
async fn a_client_gets_the_conversation_and_then_what_is_new() {
    let (host, terminal) = terminal::channel();
    let conversation = Conversation::in_terminal(&terminal);
    for text in ["1", "2", "3"] {
        conversation.writes(&said("user", text));
    }
    let mut follower = Follower::new(terminal.clone(), 2).unwrap();
    let first = follower.next().await.unwrap();
    assert_eq!(entries(&first[0]), (0, vec!["2", "3"], true));
    assert_eq!(first[1..], [now(&terminal, Turn::Ready)]);

    conversation.writes(&said("assistant", "4"));
    let next = follower.next().await.unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(entries(&next[0]), (3, vec!["4"], true));

    // More than it follows comes at once, and the client may not think that nothing is between.
    for text in ["5", "6", "7"] {
        conversation.writes(&said("assistant", text));
    }
    let next = follower.next().await.unwrap();
    assert_eq!(entries(&next[0]), (0, vec!["6", "7"], true));

    conversation.is_prompted("Go on.");
    assert_eq!(
        follower.next().await.unwrap(),
        [now(&terminal, Turn::Working)]
    );

    // What the agent wrote last still comes.
    conversation.writes(&said("assistant", "8"));
    drop(host);
    assert_eq!(entries(&follower.next().await.unwrap()[0]).1, ["8"]);
    assert!(follower.next().await.is_none());
}

#[tokio::test(start_paused = true)]
async fn another_conversation_begins_from_its_start() {
    let (_host, terminal) = terminal::channel();
    let mut conversation = Conversation::in_terminal(&terminal);
    conversation.writes(&said("user", "1"));
    let mut follower = Follower::new(terminal.clone(), 9).unwrap();
    assert_eq!(
        entries(&follower.next().await.unwrap()[0]),
        (0, vec!["1"], false)
    );

    conversation.record.set_file_name("other.jsonl");
    conversation.says(nook_agent::Said::Started);
    // Nothing of it is there yet, and nothing of the one before may stay.
    assert_eq!(
        entries(&follower.next().await.unwrap()[0]),
        (0, vec![], false)
    );
    conversation.writes(&said("user", "2"));
    assert_eq!(
        entries(&follower.next().await.unwrap()[0]),
        (0, vec!["2"], false)
    );
    fs::write(&conversation.record, "").unwrap();
    assert_eq!(
        entries(&follower.next().await.unwrap()[0]),
        (0, vec![], false)
    );
}

#[tokio::test(start_paused = true)]
async fn a_long_conversation_comes_in_messages_that_fit() {
    let (_host, terminal) = terminal::channel();
    let conversation = Conversation::in_terminal(&terminal);
    let long = "x".repeat(99_000);
    for _ in 0..30 {
        conversation.writes(&said("user", &long));
    }
    let mut follower = Follower::new(terminal.clone(), 100).unwrap();
    let first = follower.next().await.unwrap();
    let (_, messages) = first.split_last().unwrap();
    let mut next = 0;
    for message in messages {
        assert!(serde_json::to_vec(message).unwrap().len() < MAX_LINE_BYTES);
        let (from, texts, _) = entries(message);
        assert_eq!(from, next);
        assert_ne!(texts.len(), 0);
        next += texts.len() as u64;
    }
    assert_eq!(next, 30);
    assert!(messages.len() > 5);
}

#[test]
fn an_agent_without_a_chat_cannot_be_followed() {
    let (_host, terminal) = terminal::channel();
    let error = Follower::new(terminal, 9).unwrap_err();
    assert!(matches!(error, Error::NoChat));
}
