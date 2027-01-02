//! `docs/security-model.md#an-answer-in-a-conversation`

use std::time::Duration;

use nook_agent::Asking;
use nook_agent::chat::{CallKey, Noted};
use nook_protocol::chat::{AnswerOutcome, Asked, Choice, Item, Picked, Question, Reply, Turn};
use serde_json::{Value, json};
use tokio::time::{Instant, timeout};

use super::{TAKEN_WITHIN, Talk};
use crate::records::activity::Watch;
use crate::run::talk::fixture::{Conversation, begins, begins_as, calls, ends, is_refused, write};

const YES: Reply = Reply::Yes {
    for_conversation: false,
};

fn plan() -> Asking {
    Asking {
        question: Question::Plan {
            text: "1. Count".to_owned(),
        },
        key: CallKey {
            input: String::new(),
            purpose: None,
        },
        subagent: None,
    }
}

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

    conversation.writes(&begins_as("t2", "make"));
    let is_sure = talk.until(|talk| talk.turn(&Watch::default()) == Turn::Ready);
    timeout(Duration::from_secs(60), is_sure).await.unwrap();
}

/// The terminal can show its dialog until then, and an enter would say yes.
#[tokio::test(start_paused = true)]
async fn the_turn_is_unclear_from_an_answer_until_its_proof() {
    let conversation = Conversation::new(Talk::default());
    let talk = &conversation.talk;
    let turn = || talk.turn(&Watch::default());
    let mut asks = conversation.asks("make");
    let id = shown(talk).unwrap().id;
    let agent = async {
        asks.reply().await.unwrap();
        drop(asks);
        assert_eq!(turn(), Turn::Unclear);
        conversation.writes(&begins("make"));
    };
    let (outcome, ()) = tokio::join!(talk.answer(&id, YES), agent);
    assert_eq!(
        (outcome.unwrap(), turn()),
        (AnswerOutcome::Taken, Turn::Ready)
    );

    // What the agent does not prove is over with its turn.
    let mut asks = conversation.asks("make test");
    let id = shown(talk).unwrap().id;
    let (outcome, _) = tokio::join!(talk.answer(&id, YES), asks.reply());
    assert_eq!(
        (outcome.unwrap(), turn()),
        (AnswerOutcome::NotTaken, Turn::Unclear)
    );
    conversation.ends_turn(false);
    assert_eq!(turn(), Turn::Ready);
}

/// The agent can ask for the same twice at once, and the second dialog is still there.
#[tokio::test(start_paused = true)]
async fn one_call_proves_the_answer_to_one_question() {
    let conversation = Conversation::new(Talk::default());
    let talk = &conversation.talk;
    conversation.writes(&calls("t1", "make"));
    conversation.writes(&calls("t2", "make"));
    let mut first = conversation.asks("make");
    let mut second = conversation.asks("make");
    let id_of = |place: usize| talk.state().open[place].shown.id.clone();
    let ids = [id_of(0), id_of(1)];

    // The second is answered first, so the call that begins is that one.
    let agent = async {
        second.reply().await.unwrap();
        conversation.writes(&begins_as("t2", "make"));
    };
    let (outcome, ()) = tokio::join!(talk.answer(&ids[1], YES), agent);
    assert_eq!(outcome.unwrap(), AnswerOutcome::Taken);
    conversation.writes(&ends("t2"));
    let waits = timeout(Duration::from_secs(60), first.reply()).await;
    assert!(waits.is_err(), "nobody has answered it");
    assert_eq!(shown(talk).unwrap().id, ids[0]);

    let agent = async {
        first.reply().await.unwrap();
        conversation.writes(&begins_as("t1", "make"));
    };
    let (outcome, ()) = tokio::join!(talk.answer(&ids[0], YES), agent);
    assert_eq!(outcome.unwrap(), AnswerOutcome::Taken);
}

/// Somebody can be faster in the terminal, and say something else.
#[tokio::test(start_paused = true)]
async fn an_answer_counts_only_if_the_record_has_the_same() {
    let no = Reply::No { why: String::new() };
    let taken = AnswerOutcome::Taken;
    let other = AnswerOutcome::AlreadyAnswered;
    for (reply, line, outcome) in [
        (YES, is_refused("t1"), other),
        (YES, ends("t1"), taken),
        (no.clone(), is_refused("t1"), taken),
        (no.clone(), begins_as("t1", "make"), other),
        (no, ends("t1"), other),
    ] {
        let conversation = Conversation::new(Talk::default());
        let talk = &conversation.talk;
        conversation.writes(&calls("t1", "make"));
        let mut asks = conversation.asks("make");
        let id = shown(talk).unwrap().id;
        let agent = async {
            asks.reply().await.unwrap();
            conversation.writes(&line);
        };
        let (got, ()) = tokio::join!(talk.answer(&id, reply.clone()), agent);
        assert_eq!(got.unwrap(), outcome, "{reply:?} {line}");
        assert_eq!(talk.turn(&Watch::default()), Turn::Ready);
    }
}

#[tokio::test(start_paused = true)]
async fn what_was_picked_counts_only_if_the_record_has_it() {
    let input = |answers: Value| {
        json!({
            "questions": [{
                "question": "Where?", "header": "Count", "multiSelect": false,
                "options": [{ "label": "Database", "description": "" },
                            { "label": "Memory", "description": "" }],
            }],
            "answers": answers,
        })
    };
    for (answer, outcome) in [
        ("Memory", AnswerOutcome::Taken),
        ("Database", AnswerOutcome::AlreadyAnswered),
    ] {
        let conversation = Conversation::new(Talk::default());
        let talk = &conversation.talk;
        let option = |label: &str| Choice {
            label: label.to_owned(),
            about: String::new(),
        };
        let item = Item {
            header: "Count".to_owned(),
            text: "Where?".to_owned(),
            options: vec![option("Database"), option("Memory")],
            several: false,
        };
        let asks = input(Value::Null);
        let call = json!({
            "type": "tool_use", "id": "t1", "name": "AskUserQuestion", "input": asks,
        });
        let call = json!({ "type": "assistant", "message": { "content": [call] } });
        let chat = talk.chat().unwrap();
        let Some(Noted::Calls { call: noted, .. }) = (chat.read)(call.to_string().as_bytes()).pop()
        else {
            panic!("it is no call");
        };
        conversation.writes(&call);
        let asking = Asking {
            question: Question::Choose { items: vec![item] },
            key: noted.key,
            subagent: None,
        };
        let mut asks = talk.ask(asking, None).unwrap();
        let id = shown(talk).unwrap().id;
        let reply = Reply::Choose {
            items: vec![Picked {
                options: vec![1],
                own: None,
            }],
        };
        let agent = async {
            asks.reply().await.unwrap();
            conversation.writes(&json!({
                "type": "call-started", "toolUseId": "t1", "name": "AskUserQuestion",
                "input": call["message"]["content"][0]["input"],
            }));
            let mut ends = ends("t1");
            ends["toolUseResult"] = input(json!({ "Where?": answer }));
            conversation.writes(&ends);
        };
        let (got, ()) = tokio::join!(talk.answer(&id, reply), agent);
        assert_eq!(got.unwrap(), outcome, "{answer}");
    }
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

/// The terminal shows nothing of it meanwhile, so nothing there is in doubt either.
#[tokio::test(start_paused = true)]
async fn what_a_subagent_asks_is_answered_in_the_chat_and_proved_by_its_record() {
    let conversation = Conversation::new(Talk::default());
    let talk = &conversation.talk;
    let record = conversation.record_of_subagent();
    for (command, proof, outcome) in [
        ("make", vec![ends("t1")], AnswerOutcome::Taken),
        ("make test", vec![], AnswerOutcome::NotTaken),
    ] {
        write(&record, &calls("t1", command));
        let mut asks = conversation.subagent_asks(command);
        let shown = shown(talk).unwrap();
        assert_eq!(shown.subagent.as_deref(), Some("general-purpose"));
        assert!(!talk.pressed(), "a key goes into the field");
        assert_eq!(talk.asked(), 0);
        let agent = async {
            assert_eq!(asks.reply().await, Some(YES));
            // The main agent does the same, which is no proof.
            conversation.writes(&begins(command));
            for line in &proof {
                write(&record, line);
            }
        };
        let (answer, ()) = tokio::join!(talk.answer(&shown.id, YES), agent);
        assert_eq!(answer.unwrap(), outcome, "{command}");
        assert_eq!(talk.turn(&Watch::default()), Turn::Ready);
    }
}

/// Claude Code shows the question there only once nook asks no more.
#[tokio::test(start_paused = true)]
async fn what_a_subagent_asks_is_left_to_the_person_at_the_terminal() {
    let conversation = Conversation::new(Talk::default());
    let talk = &conversation.talk;
    let record = conversation.record_of_subagent();
    write(&record, &calls("t1", "make"));
    let mut asks = conversation.subagent_asks("make");
    let id = shown(talk).unwrap().id;
    let reply = timeout(Duration::from_secs(600), asks.reply()).await;
    assert!(reply.is_err(), "nobody looks at the terminal");

    let watches = talk.watch_terminal();
    assert_eq!(asks.reply().await, None);
    drop((asks, watches));
    let left = shown(talk).unwrap();
    assert_eq!((&left.id, left.can_answer), (&id, false));
    assert_eq!(talk.asked(), 1);
    assert!(talk.pressed(), "a key answers it");
    let outcome = talk.answer(&id, YES).await.unwrap();
    assert_eq!(outcome, AnswerOutcome::InTerminal);

    // What can be answered in the chat comes first.
    let other = conversation.asks("make test");
    assert!(shown(talk).unwrap().can_answer);
    drop(other);
    write(&record, &ends("t1"));
    let closed = talk.until(|talk| shown(talk).is_none());
    timeout(Duration::from_secs(60), closed).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_question_without_a_record_does_not_stay_forever() {
    let conversation = Conversation::new(Talk::default());
    let talk = &conversation.talk;
    let _watches = talk.watch_terminal();
    let asking = Asking {
        subagent: Some("general-purpose".to_owned()),
        ..plan()
    };
    let mut asks = talk.ask(asking, None).unwrap();
    assert_eq!(asks.reply().await, None);
    assert_eq!(talk.turn(&Watch::default()), Turn::Unclear);
}

/// Each answer names its question, whichever the terminal shows.
#[tokio::test(start_paused = true)]
async fn two_questions_at_once_get_their_own_answers() {
    let conversation = Conversation::new(Talk::default());
    let talk = &conversation.talk;
    let mut of_subagent = conversation.subagent_asks("make");
    let first = shown(talk).unwrap().id;
    let mut of_agent = conversation.asks("make test");
    let second = talk.state().open[1].shown.id.clone();
    let agent = async {
        assert_eq!(of_agent.reply().await, Some(YES));
        conversation.writes(&begins("make test"));
    };
    let (outcome, ()) = tokio::join!(talk.answer(&second, YES), agent);
    assert_eq!(outcome.unwrap(), AnswerOutcome::Taken);
    let waits = timeout(Duration::from_secs(60), of_subagent.reply()).await;
    assert!(waits.is_err());
    assert_eq!(shown(talk).unwrap().id, first);
}

#[test]
fn an_agent_without_a_chat_asks_nobody() {
    let conversation = Conversation::new(Talk::default());
    let question = { shown(&conversation.talk) }.map(|it| it.question);
    assert_eq!(question, None);
    drop(conversation.asks("make"));
    let other = Talk::default();
    other.ask(plan(), None).unwrap_err();
}
