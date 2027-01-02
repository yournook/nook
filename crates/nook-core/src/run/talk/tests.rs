use std::fs;
use std::os::unix::fs::symlink;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_agent::{Message, Said};
use nook_protocol::chat::Turn;

use super::fixture::Conversation;
use super::{SAYS_WITHIN, Talk};
use crate::system::environment::Environment;

fn turn(talk: &Talk, rests: bool) -> Turn {
    talk.state().turn(rests, UNIX_EPOCH)
}

#[test]
fn the_agent_says_whose_turn_it_is() {
    let talk = Talk::default();
    assert_eq!(turn(&talk, false), Turn::Starting);
    // It may ask whether the person trusts the folder, which no hook tells of.
    assert_eq!(turn(&talk, true), Turn::Unclear);
    let conversation = Conversation::new(talk.clone());
    assert_eq!(turn(&talk, false), Turn::Ready);
    assert_eq!(turn(&talk, true), Turn::Ready);

    conversation.is_prompted("Go on.");
    assert_eq!(turn(&talk, false), Turn::Working);
    assert_eq!(turn(&talk, true), Turn::Unclear);
    // It makes the conversation shorter while it works.
    conversation.says(Said::Started);
    assert_eq!(turn(&talk, false), Turn::Working);
    conversation.ends_turn(false);
    assert_eq!(turn(&talk, false), Turn::Ready);
}

#[test]
fn an_agent_with_another_prompt_works_on() {
    let conversation = Conversation::new(Talk::default());
    let talk = &conversation.talk;
    for text in ["Go on.", "And test it."] {
        conversation.is_prompted(text);
    }
    conversation.ends_turn(false);
    assert_eq!(turn(talk, false), Turn::Working);
    // It took both prompts into one turn.
    assert_eq!(turn(talk, true), Turn::Ready);
    conversation.ends_turn(false);
    assert_eq!(turn(talk, false), Turn::Ready);

    for text in ["Go on.", "And test it.", "And push it."] {
        conversation.is_prompted(text);
    }
    for _ in 0..2 {
        assert!(talk.can_break_off());
        conversation.ends_turn(false);
    }
    assert_eq!(turn(talk, false), Turn::Working, "the third runs");
    assert!(talk.can_break_off());
    conversation.ends_turn(false);
    assert!(!talk.can_break_off());

    for text in ["Go on.", "And test it."] {
        conversation.is_prompted(text);
    }
    conversation.ends_turn(true);
    assert_eq!(turn(talk, false), Turn::Ready);
    assert_eq!(talk.restored().as_deref(), Some("And test it."));
}

#[test]
fn a_text_that_the_agent_does_not_tell_of_may_have_opened_a_menu() {
    let conversation = Conversation::new(Talk::default());
    let talk = &conversation.talk;
    let after = |time| talk.state().turn(true, UNIX_EPOCH + time);
    let (soon, later) = (SAYS_WITHIN / 2, SAYS_WITHIN);

    talk.sent(UNIX_EPOCH);
    assert_eq!(after(soon), Turn::Ready);
    assert_eq!(after(later), Turn::Unclear);
    talk.closed_menu();
    assert_eq!(after(later), Turn::Ready);

    talk.sent(UNIX_EPOCH);
    conversation.is_prompted("Go on.");
    conversation.ends_turn(false);
    assert_eq!(after(later), Turn::Ready);
}

/// A record is shown to the person, also on another device, and the agent says where it is.
#[test]
fn only_a_file_among_the_records_of_the_agent_is_a_record() {
    let conversation = Conversation::new(Talk::default());
    let talk = &conversation.talk;
    assert_eq!(talk.record().as_ref(), Some(&conversation.record));

    let secret = conversation.home.path().join("secret");
    fs::write(&secret, "").unwrap();
    let records = conversation.record.parent().unwrap();
    let (link, folder) = (records.join("link.jsonl"), records.join("folder"));
    symlink(&secret, &link).unwrap();
    symlink(conversation.home.path(), &folder).unwrap();
    let not_there = records.join("none/s.jsonl");
    for named in [
        secret,
        link,
        folder.join("secret"),
        records.join("../../../secret"),
        not_there.clone(),
    ] {
        talk.hear(&Message {
            session: None,
            transcript: Some(named.clone()),
            can_be_told: false,
            said: Said::Started,
        });
        let record = talk.record();
        assert_eq!(record.as_ref(), Some(&conversation.record), "{named:?}");
    }
    // The agent makes the folder later, and names the file only once.
    fs::create_dir(not_there.parent().unwrap()).unwrap();
    assert_eq!(talk.record(), Some(not_there));

    let other = Talk::default();
    other.begin(None, &Environment::from_iter([("HOME", "/")]));
    other.hear(&Message {
        session: None,
        transcript: Some(conversation.record.clone()),
        can_be_told: false,
        said: Said::Started,
    });
    assert_eq!(other.record(), None);
}

#[tokio::test(start_paused = true)]
async fn a_prompt_counts_only_if_it_came_since() {
    let conversation = Conversation::new(Talk::default());
    let talk = &conversation.talk;
    conversation.is_prompted("Go on.");
    let before = talk.heard();
    let waits = talk.until_heard(before, |it| it == "Go on.");
    let waits = tokio::time::timeout(Duration::from_secs(9), waits);
    assert!(waits.await.is_err());

    let waits = talk.until_heard(before, |it| it == "Go on.");
    tokio::join!(waits, async {
        conversation.is_prompted("And test it.");
        conversation.is_prompted("Go on.");
    });
}

#[test]
fn a_clock_that_was_set_back_does_not_hide_a_doubt_for_long() {
    let talk = Talk::default();
    talk.sent(SystemTime::now() + Duration::from_secs(3600));
    assert_eq!(talk.state().turn(false, SystemTime::now()), Turn::Unclear);
}
