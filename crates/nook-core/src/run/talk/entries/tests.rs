use nook_agent::chat::{Call, CallEnd, CallKey, Called, Noted};
use nook_protocol::chat::{Done, Entry, EntryKind};
use nook_protocol::operation::Operation;

use super::{ENTRY_LIMIT, Entries, OPERATIONS_LIMIT, TEXT_LIMIT, length};

fn person(text: &str) -> Noted {
    let text = text.to_owned();
    Noted::Person { at: None, text }
}

fn calls(id: &str, what: Called) -> Noted {
    let id = id.to_owned();
    let key = CallKey {
        input: String::new(),
        purpose: None,
    };
    let call = Call { key, what };
    Noted::Calls { at: None, id, call }
}

fn command(command: &str) -> Operation {
    let command = command.to_owned();
    Operation::Command { command }
}

fn does(id: &str) -> Noted {
    calls(id, Called::Operation(command(id)))
}

fn ends(id: &str, end: CallEnd, answers: &[(&str, &str)]) -> Noted {
    let owned = |&(to, answer): &(&str, &str)| (to.to_owned(), answer.to_owned());
    Noted::Ends {
        id: id.to_owned(),
        end,
        allowed: None,
        answers: answers.iter().map(owned).collect(),
    }
}

fn done(id: &str, end: Option<CallEnd>) -> Done {
    let operation = command(id);
    Done { operation, end }
}

fn add(entries: &mut Entries, noted: impl IntoIterator<Item = Noted>) -> Option<(u64, Vec<Entry>)> {
    noted.into_iter().for_each(|it| entries.add(it));
    entries.take_changed()
}

fn kinds(changed: Option<(u64, Vec<Entry>)>) -> (u64, Vec<EntryKind>) {
    let (from, entries) = changed.unwrap();
    let numbers = entries.iter().map(|it| it.number);
    assert!(numbers.eq(from..from + entries.len() as u64));
    (from, entries.into_iter().map(|it| it.what).collect())
}

#[test]
fn what_an_agent_did_between_two_texts_is_one_entry_that_changes() {
    let mut entries = Entries::new(10);
    let text = EntryKind::Person {
        text: "Go on.".to_owned(),
    };
    let did = |operations| EntryKind::Did { operations };
    let changed = add(&mut entries, [person("Go on."), does("ls"), does("make")]);
    let begun = did(vec![done("ls", None), done("make", None)]);
    assert_eq!(kinds(changed), (0, vec![text.clone(), begun]));
    assert_eq!(add(&mut entries, []), None);

    let changed = add(&mut entries, [person("Go on."), does("rm")]);
    assert_eq!(
        kinds(changed),
        (2, vec![text.clone(), did(vec![done("rm", None)])])
    );
    let ended = [
        ends("make", CallEnd::Failed, &[]),
        ends("none", CallEnd::Failed, &[]),
    ];
    let failed = Some(CallEnd::Failed);
    let ended = kinds(add(&mut entries, ended));
    assert_eq!(ended.0, 1);
    assert_eq!(
        ended.1[0],
        did(vec![done("ls", None), done("make", failed)])
    );
}

#[test]
fn a_question_and_a_plan_come_once_it_is_known_what_became_of_them() {
    let mut entries = Entries::new(10);
    let texts = vec!["Where?".to_owned(), "Which?".to_owned()];
    let plan = || Called::Plan {
        text: "1. Count".to_owned(),
    };
    let asks = calls("q", Called::Question { texts });
    let plans = ["p1", "p2", "p3"].map(|id| calls(id, plan()));
    assert_eq!(add(&mut entries, [asks].into_iter().chain(plans)), None);

    let ended = [
        ends("q", CallEnd::Succeeded, &[("Where?", "Memory")]),
        ends("p1", CallEnd::Refused, &[]),
        ends("p2", CallEnd::Failed, &[]),
        ends("p3", CallEnd::Succeeded, &[]),
    ];
    let answered = |question: &str, answer: Option<&str>| EntryKind::Answered {
        question: question.to_owned(),
        answer: answer.map(str::to_owned),
    };
    let planned = |is_approved| EntryKind::Planned {
        text: "1. Count".to_owned(),
        is_approved,
    };
    let expected = vec![
        answered("Where?", Some("Memory")),
        answered("Which?", None),
        planned(false),
        planned(true),
    ];
    assert_eq!(kinds(add(&mut entries, ended)), (0, expected));
}

#[test]
fn only_the_newest_entries_are_kept() {
    let mut entries = Entries::new(2);
    let numbers = |changed: Option<(u64, Vec<Entry>)>| {
        let (from, entries) = changed.unwrap();
        let numbers: Vec<_> = entries.iter().map(|it| it.number).collect();
        (from, numbers)
    };
    let changed = add(&mut entries, (0..9).map(|_| person("x")));
    assert_eq!(numbers(changed), (0, vec![7, 8]));
    let changed = add(
        &mut entries,
        [does("ls")].into_iter().chain((0..5).map(|_| person("x"))),
    );
    assert_eq!(numbers(changed), (9, vec![13, 14]));
    assert_eq!(add(&mut entries, [ends("ls", CallEnd::Failed, &[])]), None);
}

#[test]
fn what_is_too_long_for_a_message_is_said_to_be_left_out() {
    let mut entries = Entries::new(10);
    let long = "é".repeat(TEXT_LIMIT / 2 + 1);
    let (_, changed) = kinds(add(&mut entries, [person(&long)]));
    let text = long[..TEXT_LIMIT].to_owned();
    assert_eq!(changed, [EntryKind::Person { text }, EntryKind::NotShown]);
    let unknown = [Noted::Unknown { at: None }, Noted::Unknown { at: None }];
    assert_eq!(add(&mut entries, unknown), None);

    // Each control character becomes six in a message.
    let odd = || calls("x", Called::Operation(command(&"\u{1}".repeat(4000))));
    let many = (0..=OPERATIONS_LIMIT).map(|_| odd());
    let (_, changed) = kinds(add(&mut entries, many));
    assert_eq!(changed[0], EntryKind::NotShown);
    let EntryKind::Did { operations } = &changed[1] else {
        panic!("{changed:?}");
    };
    assert_eq!(operations.len(), 1);
    let (number, at, what) = (0, None, changed[1].clone());
    assert!(length(&Entry { number, at, what }) < ENTRY_LIMIT);
}
