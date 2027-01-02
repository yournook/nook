//! `docs/security-model.md#an-answer-in-a-conversation`

use std::time::Duration;

use nook_protocol::chat::{AnswerOutcome, Asked, Reply, Turn};
use tokio::time::{Instant, timeout};

use super::{TAKEN_WITHIN, Talk};
use crate::records::activity::Watch;
use crate::run::talk::fixture::{Conversation, begins, calls, ends};

const YES: Reply = Reply::Yes {
    for_conversation: false,
};

/// What the person sees.
fn shown(talk: &Talk) -> Option<Asked> {
    match talk.turn(&Watch::default()) {
        Turn::Asks(asked) => Some(*asked),
        _ => None,
    }
}

#[tokio::test(start_paused = true)]
async fn an_answer_belongs_to_the_question_that_was_shown_and_counts_once() {
    let conversation = Conversation::new(Talk::default());
    let talk = &conversation.talk;
    let mut first = conversation.asks("make");
    let id = shown(talk).unwrap().id;
    let mut second = conversation.asks("rm -r .");
    assert_eq!(shown(talk).unwrap().id, id);

    assert_eq!(
        talk.answer("another", YES).await.unwrap(),
        AnswerOutcome::AlreadyAnswered
    );
    let agent = async {
        assert_eq!(first.reply().await, Some(YES));
        conversation.writes(&begins("make"));
    };
    let (outcome, ()) = tokio::join!(talk.answer(&id, YES), agent);
    assert_eq!(outcome.unwrap(), AnswerOutcome::Taken);

    // The same press again is no answer to the next question.
    assert_eq!(
        talk.answer(&id, YES).await.unwrap(),
        AnswerOutcome::AlreadyAnswered
    );
    assert!(
        timeout(Duration::from_secs(60), second.reply())
            .await
            .is_err()
    );
    assert_ne!(shown(talk).unwrap().id, id);
}

#[tokio::test(start_paused = true)]
async fn only_an_answer_to_all_of_the_question_reaches_the_agent() {
    let conversation = Conversation::new(Talk::default());
    let talk = &conversation.talk;
    let mut asks = conversation.asks("make");
    let id = shown(talk).unwrap().id;
    let for_conversation = Reply::Yes {
        for_conversation: true,
    };
    for wrong in [for_conversation, Reply::Choose { items: Vec::new() }] {
        talk.answer(&id, wrong).await.unwrap_err();
    }

    // Somebody begins to answer in the terminal.
    assert!(talk.pressed());
    assert!(!shown(talk).unwrap().can_answer);
    assert_eq!(
        talk.answer(&id, YES).await.unwrap(),
        AnswerOutcome::InTerminal
    );
    assert!(
        timeout(Duration::from_secs(60), asks.reply())
            .await
            .is_err()
    );
}

#[tokio::test(start_paused = true)]
async fn nobody_is_told_that_an_answer_was_taken_without_a_proof() {
    let conversation = Conversation::new(Talk::default());
    let talk = &conversation.talk;
    // It did the same before, and another thing later.
    conversation.writes(&begins("make"));
    let mut asks = conversation.asks("make");
    let id = shown(talk).unwrap().id;

    let asked_at = Instant::now();
    let agent = async {
        asks.reply().await.unwrap();
        conversation.writes(&begins("make test"));
    };
    let (outcome, ()) = tokio::join!(talk.answer(&id, YES), agent);

    assert_eq!(outcome.unwrap(), AnswerOutcome::NotTaken);
    assert!(asked_at.elapsed() >= TAKEN_WITHIN);
    // The question can still be there.
    assert_eq!(talk.turn(&Watch::default()), Turn::Unclear);
}

#[tokio::test(start_paused = true)]
async fn the_end_of_the_call_is_a_proof_too() {
    let conversation = Conversation::new(Talk::default());
    let talk = &conversation.talk;
    for line in [calls("t1", "make"), ends("t1"), calls("t2", "make")] {
        conversation.writes(&line);
    }
    let mut asks = conversation.asks("make");
    let id = shown(talk).unwrap().id;
    let agent = async {
        asks.reply().await.unwrap();
        conversation.writes(&ends("t2"));
    };
    let (outcome, ()) = tokio::join!(talk.answer(&id, YES), agent);
    assert_eq!(outcome.unwrap(), AnswerOutcome::Taken);
}

#[tokio::test(start_paused = true)]
async fn an_answer_in_the_terminal_closes_the_question() {
    let conversation = Conversation::new(Talk::default());
    let mut asks = conversation.asks("make");
    let id = shown(&conversation.talk).unwrap().id;
    conversation.writes(&begins("make"));
    assert_eq!(asks.reply().await, None);

    // The program of the agent that asked ends then.
    drop(asks);
    assert_eq!(shown(&conversation.talk), None);
    let outcome = conversation.talk.answer(&id, YES).await.unwrap();
    assert_eq!(outcome, AnswerOutcome::AlreadyAnswered);
}

#[test]
fn an_agent_without_a_chat_asks_nobody() {
    let conversation = Conversation::new(Talk::default());
    let question = { shown(&conversation.talk) }.map(|it| it.question);
    assert_eq!(question, None);
    drop(conversation.asks("make"));
    let other = Talk::default();
    let question = nook_protocol::chat::Question::Plan {
        text: "1. Count".to_owned(),
    };
    other.ask(question, String::new()).unwrap_err();
}
