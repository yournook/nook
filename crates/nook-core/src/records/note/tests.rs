use std::fs;
use std::path::PathBuf;

use nook_protocol::event::{AgentNote, Decider, Decision, Event, StateChanged, Verdict};
use nook_test_support::TempHome;

use super::{
    ASKS_WHETHER_DONE, FORM, LastMessage, MESSAGE_LIMIT, find, last_message, read, says_done,
    with_form, with_question,
};
use crate::records::store::fixture::{self, note, recorded};
use crate::records::task::history::History;
use crate::records::task::{Task, TaskState};

fn incomplete(text: &str) -> AgentNote {
    AgentNote {
        is_complete: false,
        ..note(text)
    }
}

fn log(printed: impl AsRef<[u8]>) -> (TempHome, PathBuf) {
    let home = TempHome::new();
    let path = home.path().join("agent.stdout");
    fs::write(&path, printed).unwrap();
    (home, path)
}

fn said(printed: impl AsRef<[u8]>) -> Option<LastMessage> {
    let (_home, path) = log(printed);
    last_message(&path).unwrap()
}

fn left(printed: impl AsRef<[u8]>, prompt: &str) -> Option<AgentNote> {
    let (_home, path) = log(printed);
    read(&path, prompt, None).unwrap()
}

#[test]
fn a_note_in_json_is_found_if_the_kind_of_the_agent_can_read_that() {
    let said = |text: &str| {
        let item = serde_json::json!({ "type": "agent_message", "text": text });
        let line = serde_json::json!({ "type": "item.completed", "item": item });
        format!("{line}\n{{\"type\":\"turn.completed\"}}\n")
    };
    let read_as = |printed: &str, kind: &str| {
        let (_home, path) = log(printed);
        read(&path, "do it", Some(kind.parse().unwrap())).unwrap()
    };
    let form = "Done.\n<nook-note>\na\u{1b}[1m\u{7}\n\tb\n</nook-note>";
    let printed = said(form);
    assert_eq!(read_as(&printed, "codex"), Some(note("a\n    b")));
    assert_eq!(read_as(&printed, "claude-code"), None);
    assert_eq!(left(&printed, "do it"), None);
    assert_eq!(read_as(form, "codex"), Some(note("a\n    b")));
    assert_eq!(read_as(&(printed + &said("Done.")), "codex"), None);
    let long = said(&format!("{form}\n{}", "\n".repeat(MESSAGE_LIMIT)));
    assert_eq!(read_as(&long, "codex"), None);
    // Each of these characters takes six bytes in JSON.
    let wide = format!("{}\n{form}", "\u{1}".repeat(100_000));
    assert_eq!(read_as(&said(&wide), "codex"), Some(note("a\n    b")));
}

#[test]
fn a_note_is_what_stands_between_its_two_lines() {
    for (message, expected) in [
        ("Done.\n<nook-note>\na\n\nb\n</nook-note>\n", "a\n\nb"),
        ("<nook-note>a</nook-note>", "a"),
        ("  <nook-note> a\nb </nook-note>  \nBye.", "a\nb"),
        ("<nook-note>\r\na\r\n</nook-note>\r\n", "a"),
        ("```\n<nook-note>\n変更\n</nook-note>\n```", "変更"),
    ] {
        for prompt in ["do it", ""] {
            assert_eq!(left(message, prompt), Some(note(expected)), "{message:?}");
        }
    }
}

#[test]
fn a_message_without_the_form_has_no_note() {
    for message in [
        "",
        "Done.",
        "I left no <nook-note> here.",
        "The form is <nook-note>text</nook-note>",
        "<nook-note>\n \n</nook-note>",
        "Done.\n<nook-note>\n",
    ] {
        assert_eq!(find(message), None, "{message:?}");
    }
}

#[test]
fn a_wrong_form_loses_nothing() {
    for (message, expected) in [
        ("Done.\n<nook-note>\na\nb\n", "a\nb"),
        ("a\nb\n</nook-note>\nBye.", "a\nb"),
        ("a\n</nook-note>\n<nook-note>\nb", "b"),
    ] {
        assert_eq!(find(message), Some(incomplete(expected)), "{message:?}");
    }
}

#[test]
fn a_form_inside_the_form_and_a_second_note_are_part_of_the_note() {
    let inner = "a\n<nook-note>\nb\n</nook-note>\nc";
    let nested = format!("<nook-note>\n{inner}\n</nook-note>");
    assert_eq!(find(&nested), Some(note(inner)));

    let two = "<nook-note>\na\n</nook-note>\nb\n<nook-note>\nc\n</nook-note>";
    let both = "a\n</nook-note>\nb\n<nook-note>\nc";
    assert_eq!(find(two), Some(note(both)));
}

#[test]
fn a_long_note_is_cut_between_characters_and_says_so() {
    let in_form = |text: &str| format!("<nook-note>\n{text}\n</nook-note>");
    let cut = |text: &str| AgentNote {
        is_cut: true,
        ..note(text)
    };
    // This is not the constant, so that a wrong one is noticed.
    let fits = "x".repeat(4096);
    assert_eq!(find(&in_form(&fits)), Some(note(&fits)));
    assert_eq!(find(&in_form(&format!("{fits}x"))), Some(cut(&fits)));

    let short = "x".repeat(4095);
    assert_eq!(find(&in_form(&format!("{short}変"))), Some(cut(&short)));
}

#[test]
fn a_note_whose_beginning_is_too_far_from_the_end_is_not_complete() {
    let printed = format!("<nook-note>\n{}\n</nook-note>", "x".repeat(MESSAGE_LIMIT));
    let found = left(printed, "do it").unwrap();
    assert!(!found.is_complete);
    assert!(found.is_cut);
}

#[test]
fn the_last_note_of_a_run_counts() {
    let created = Event::TaskCreated(fixture::created("nook/1"));
    let left = ["a", "b"].map(|text| Event::NoteLeft(note(text)));
    let events = recorded([created].into_iter().chain(left));
    let task = { events.iter() }.fold(None, Task::after);
    assert_eq!(task.unwrap().note.as_deref(), Some("b"));
    assert_eq!(History::read(events).unread_notes, [(1, note("b"))]);
}

#[test]
fn the_form_in_the_prompt_is_no_note() {
    assert_eq!(find(FORM), None);
    assert_eq!(with_form(" a\n"), format!(" a\n\n\n{FORM}"));
    let asked = "Explain this:\n<nook-note>\nhello\n</nook-note>";
    let prompt = with_form(asked);
    assert_eq!(prompt, format!("{asked}\n\n{FORM}"));
    let after = |answer: &str| left(format!("> start\n{prompt}\n{answer}"), &prompt);
    assert_eq!(after("Done."), None);
    assert_eq!(after("<nook-note>\na\n</nook-note>"), Some(note("a")));
    let long = format!("{}\n{asked}", "and more\n".repeat(MESSAGE_LIMIT));
    assert_eq!(left(&long, &long), None);
    let answer = format!("{}\n", "x".repeat(MESSAGE_LIMIT - 1));
    assert_eq!(left(format!("{asked}{answer}"), asked), None);
}

#[test]
fn control_characters_are_not_part_of_a_note_or_a_message() {
    let printed = "\u{1b}[1m<nook-note>\u{1b}[0m\na\u{1b}[2J\0b\u{7}\n\tc\u{1b}]8;;x\n</nook-note>";
    assert_eq!(left(printed, "do it"), Some(note("ab\n    c8;;x")));
    let message = said(printed).unwrap();
    assert_eq!(message.text, "<nook-note>\nab\n    c8;;x\n</nook-note>");
}

#[test]
fn the_last_message_is_the_end_of_the_output() {
    let whole = |text: &str| {
        Some(LastMessage {
            text: text.to_owned(),
            is_cut: false,
        })
    };
    assert_eq!(said("\n  a\n\nb\n\n"), whole("  a\n\nb"));
    assert_eq!(said(" \n\n"), None);
    assert_eq!(said(b"\xbfa\xffb"), whole("\u{fffd}a\u{fffd}b"));
    let cut = |text: &str| {
        Some(LastMessage {
            text: text.to_owned(),
            is_cut: true,
        })
    };
    // This is not the constant, so that a wrong one is noticed.
    let fits = "x".repeat(16384);
    assert_eq!(said(&fits), whole(&fits));
    assert_eq!(said(format!("x{fits}")), cut(&fits));

    for (character, rest) in [("変", 1), ("🦀", 3)] {
        let end = "x".repeat(16384 - rest);
        assert_eq!(said(format!("{character}{end}")), cut(&end));
    }
    // Each of these bytes becomes a longer character.
    let wide = said(vec![0xff; MESSAGE_LIMIT]).unwrap();
    assert!(wide.is_cut);
    assert_eq!(wide.text.len(), MESSAGE_LIMIT / 3 * 3);
}

#[test]
fn a_log_that_is_gone_is_an_error() {
    let (home, _) = log("");
    assert!(last_message(&home.path().join("none")).is_err());
}

#[test]
fn a_note_is_unread_until_a_person_decides() {
    use TaskState::{Failed, NeedsReview, Passed, Preparing, Verifying};

    let change = |from, to, verdict: Option<Verdict>| {
        Event::StateChanged(StateChanged {
            decision: verdict.map(|verdict| Decision {
                by: Decider::User,
                commit: "c0ffee".to_owned(),
                verdict,
            }),
            ..fixture::change(from, to, "test")
        })
    };
    let left = |text: &str| Event::NoteLeft(note(text));
    let approved = Verdict::Approved { reason: None };
    let rejected = Verdict::Rejected {
        reason: "no".to_owned(),
    };
    let events = recorded([
        left("a"),
        change(Verifying, Failed, None),
        change(Failed, Preparing, None),
        left("b"),
        change(Verifying, NeedsReview, None),
        change(NeedsReview, Failed, Some(rejected)),
        change(Failed, Preparing, None),
        left("c"),
        change(Verifying, NeedsReview, None),
        change(NeedsReview, Passed, Some(approved)),
    ]);

    let unread = |end| History::read(events[..end].to_vec()).unread_notes;
    assert_eq!(unread(5), [(1, note("a")), (2, note("b"))]);
    assert_eq!(unread(6), []);
    assert_eq!(unread(9), [(3, note("c"))]);
    assert_eq!(unread(events.len()), []);
}

fn is_done(printed: &str, kind: Option<&str>) -> bool {
    let (_home, path) = log(printed);
    says_done(&path, kind.map(|kind| kind.parse().unwrap())).unwrap()
}

#[test]
fn only_the_last_line_of_the_last_message_says_that_everything_is_done() {
    for said in [
        "<nook-done/>",
        "All of it is there.\n<nook-done/>\n",
        "<nook-note>\nThe docs are wrong.\n</nook-note>\n\n  <nook-done/>  \n\n",
    ] {
        assert!(is_done(said, None), "{said}");
    }
    for said in [
        "",
        "Everything is done.",
        "It ends with <nook-done/>",
        "<nook-done/> is what I cannot say yet.",
        "<nook-done/>\nThe tests are missing.",
        "<nook-done/>\n<nook-note>\nThe tests are missing.\n</nook-note>",
        "<nook-done>",
        ASKS_WHETHER_DONE,
        &with_question("do it"),
    ] {
        assert!(!is_done(said, None), "{said}");
    }
}

#[test]
fn a_message_in_json_says_that_everything_is_done_if_the_kind_can_read_that() {
    let item = serde_json::json!({ "type": "agent_message", "text": "Done.\n<nook-done/>" });
    let line = serde_json::json!({ "type": "item.completed", "item": item });
    let printed = format!("{line}\n{{\"type\":\"turn.completed\"}}\n");
    assert!(is_done(&printed, Some("codex")));
    assert!(!is_done(&printed, Some("claude-code")));
    assert!(!is_done(&printed, None));
}
