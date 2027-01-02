use nook_protocol::chat::{CallEnd, Choice as Option_, Detail, Done, EntryKind, Item, Picked};
use nook_protocol::operation::Operation;

use super::*;

fn now(turn: Turn) -> ChatNow {
    ChatNow {
        turn,
        has_unsent_text: false,
    }
}

fn asks(id: &str, question: Question) -> ChatNow {
    now(Turn::Asks(Box::new(Asked {
        id: id.to_owned(),
        can_answer: true,
        question,
    })))
}

fn heard(now: ChatNow) -> Chat {
    let mut chat = Chat::default();
    chat.hear_now(now);
    chat
}

fn entries(kinds: &[EntryKind]) -> Vec<Entry> {
    let entries = kinds.iter().zip(0..).map(|(what, number)| Entry {
        number,
        at: None,
        what: what.clone(),
    });
    entries.collect()
}

fn person(text: &str) -> EntryKind {
    let text = text.to_owned();
    EntryKind::Person { text }
}

fn command(command: &str) -> Operation {
    let command = command.to_owned();
    Operation::Command { command }
}

fn permit(for_conversation: &[&str]) -> Question {
    Question::Permit {
        operation: command("rm\u{202e} a\nls"),
        details: vec![Detail {
            name: "description".to_owned(),
            text: "Clean".to_owned(),
        }],
        for_conversation: for_conversation.iter().map(|&it| it.to_owned()).collect(),
    }
}

fn item(text: &str, several: bool) -> Item {
    let option = |label: &str| Option_ {
        label: label.to_owned(),
        about: String::new(),
    };
    Item {
        header: "Count".to_owned(),
        text: text.to_owned(),
        options: vec![option("Memory"), option("Disk"), option("Paper")],
        several,
    }
}

fn choose(items: &[Item]) -> Question {
    let items = items.to_vec();
    Question::Choose { items }
}

fn answer(question: &str, reply: Reply) -> Wish {
    let question = question.to_owned();
    Wish::Answer { question, reply }
}

fn picked(options: &[usize], own: Option<&str>) -> Picked {
    Picked {
        options: options.to_vec(),
        own: own.map(str::to_owned),
    }
}

fn presses(chat: &Chat) -> Vec<Press> {
    let asks = chat.stand(true).asks.unwrap();
    asks.buttons.iter().map(|button| button.press).collect()
}

fn says(chat: &Chat) -> (String, Help) {
    let notice = chat.stand(true).notice.unwrap();
    (notice.says, notice.help)
}

#[test]
fn an_app_gets_only_the_rows_that_changed() {
    let mut chat = Chat::default();
    chat.hear_entries(0, entries(&[person("a"), person("b"), person("c")]), true);
    let first = chat.rows(0);
    assert_eq!((first.keeps, first.rows.len()), (0, 3));
    assert!(chat.stand(true).has_earlier);
    let none = chat.rows(first.version);
    assert_eq!((none.keeps, none.rows), (3, vec![]));

    chat.hear_entries(1, entries(&[person("B")]), false);
    let text = "B".to_owned();
    let changed = chat.rows(first.version);
    assert_eq!(
        (changed.keeps, changed.rows),
        (1, vec![Row::Person { text }])
    );
    assert!(!chat.stand(true).has_earlier);

    chat.hear_entries(0, Vec::new(), false);
    assert_eq!(chat.rows(changed.version).keeps, 0);
}

#[test]
fn what_an_agent_did_is_one_line() {
    let done = |operation, end| Done { operation, end };
    let path = "a\u{1b}".to_owned();
    let read = Operation::Read { path };
    let skill = Operation::Skill {
        name: "test".to_owned(),
    };
    let did = EntryKind::Did {
        operations: vec![
            done(command("make"), Some(CallEnd::Failed)),
            done(read.clone(), Some(CallEnd::Succeeded)),
            done(read, Some(CallEnd::Succeeded)),
            done(command("rm a"), Some(CallEnd::Refused)),
            done(skill, None),
        ],
    };
    let Row::Did { says, steps } = Row::of(did) else {
        panic!("it is another row");
    };
    let expected = "2 files read · 2 commands · 1 tool · 1 failed · 1 not allowed";
    assert_eq!(says, expected);
    let steps: Vec<_> = { steps.iter() }.map(|it| (&*it.text, it.says)).collect();
    let expected = [
        ("make", Some("It failed")),
        ("a\\u{1b}", None),
        ("a\\u{1b}", None),
        ("rm a", Some("Not allowed")),
        ("test", Some("Not finished")),
    ];
    assert_eq!(steps, expected);
}

#[test]
fn a_permission_shows_all_of_what_it_allows() {
    let chat = heard(asks("q", permit(&["npm run *", "ls"])));
    let asks = chat.stand(true).asks.unwrap();
    let detail = Part::Detail("description".to_owned(), "Clean".to_owned());
    let shown = [Part::Code("rm\\u{202e} a\nls".to_owned()), detail];
    assert_eq!(asks.parts, shown);
    let covers = asks.buttons[1].about.as_deref().unwrap();
    assert!(covers.contains("npm run *") && covers.contains("ls"));
    let all = [Press::Yes, Press::YesForConversation, Press::No];
    assert_eq!(presses(&chat), all);
    let chat = heard(super::tests::asks("q", permit(&[])));
    assert_eq!(presses(&chat), [Press::Yes, Press::No]);
}

#[test]
fn a_press_answers_only_the_question_that_was_shown_and_once() {
    let mut chat = heard(asks("new", permit(&[])));
    assert_eq!(chat.press("old", Press::Yes, ""), None);
    assert_eq!(chat.press("new", Press::YesForConversation, ""), None);
    assert_eq!(chat.press("new", Press::Choice(0), ""), None);
    assert_eq!(chat.press("new", Press::Next, ""), None);
    let yes = Reply::Yes {
        for_conversation: false,
    };
    assert_eq!(
        chat.press("new", Press::Yes, ""),
        Some(answer("new", yes.clone()))
    );
    let stand = chat.stand(true);
    assert_eq!(stand.asks.unwrap().says, Some("Sending your answer"));
    assert!(!stand.field.can_send);
    assert_eq!(chat.press("new", Press::Yes, ""), None);
    assert_eq!(chat.send("no", Some("new"), false), None);

    for (outcome, said) in [
        (AnswerOutcome::Taken, "Allowed"),
        (AnswerOutcome::NotTaken, "The agent did not take the answer"),
        (AnswerOutcome::AlreadyAnswered, "This was already answered"),
        (AnswerOutcome::InTerminal, "Answer in the terminal"),
    ] {
        chat.hear_of_answer(&yes, Ok(outcome));
        assert_eq!(says(&chat).0, said);
    }
    chat.hear_of_answer(&yes, Err("The network is gone".to_owned()));
    assert_eq!(says(&chat), ("The network is gone".to_owned(), Help::None));
    // The next question begins anew.
    chat.hear_now(asks("newer", permit(&["ls"])));
    assert_eq!(chat.stand(true).notice, None);
    let always = Reply::Yes {
        for_conversation: true,
    };
    let wish = chat.press("newer", Press::YesForConversation, "");
    assert_eq!(wish, Some(answer("newer", always)));
}

/// What a person wrote for the agent must not become the answer to a question that came meanwhile.
#[test]
fn a_text_is_for_what_was_shown_when_it_was_written() {
    let mut chat = heard(asks("q", permit(&[])));
    assert_eq!(chat.send("Go on", None, false), None);
    assert!(chat.stand(true).field.can_send);
    let field = chat.stand(true).field;
    assert_eq!((field.button, field.answers.as_deref()), ("No", Some("q")));
    let why = "Use make".to_owned();
    let wish = chat.send(" Use make\n", Some("q"), false);
    let no = Reply::No { why };
    assert_eq!(wish, Some(answer("q", no.clone())));
    assert!(!chat.stand(true).field.can_send);
    chat.hear_of_answer(&no, Ok(AnswerOutcome::NotTaken));
    assert_eq!(chat.stand(true).field.sent, 0);
    assert!(chat.send("Use make", Some("q"), false).is_some());
    chat.hear_of_answer(&no, Ok(AnswerOutcome::Taken));
    assert_eq!(chat.stand(true).field.sent, 1);
    assert_eq!(says(&chat).0, "Not allowed");

    // The other button with the same name does the same, and a yes leaves the text where it is.
    for (press, written, reply, sent) in [
        (Press::No, " Use make\n", no, 1),
        (Press::No, " ", Reply::No { why: String::new() }, 0),
        (
            Press::Yes,
            "Use make",
            Reply::Yes {
                for_conversation: false,
            },
            0,
        ),
    ] {
        let mut chat = heard(asks("q", permit(&[])));
        let wish = chat.press("q", press, written);
        assert_eq!(wish, Some(answer("q", reply.clone())));
        chat.hear_of_answer(&reply, Ok(AnswerOutcome::Taken));
        assert_eq!(chat.stand(true).field.sent, sent);
    }

    chat.hear_now(now(Turn::Ready));
    assert_eq!(chat.send("Use make", Some("q"), false), None);
    let mut chat = heard(asks(
        "p",
        Question::Plan {
            text: "1. a".to_owned(),
        },
    ));
    assert_eq!(presses(&chat), [Press::Yes]);
    assert_eq!(chat.stand(true).field.button, "Ask for changes");
    assert!(chat.send("More", Some("p"), false).is_some());
}

#[test]
fn one_press_answers_one_question() {
    let question = || asks("q", choose(&[item("Where?", false)]));
    let mut chat = heard(question());
    assert_eq!(presses(&chat), []);
    assert_eq!(chat.press("q", Press::Choice(3), ""), None);
    let items = vec![picked(&[1], None)];
    let wish = chat.press("q", Press::Choice(1), "");
    assert_eq!(wish, Some(answer("q", Reply::Choose { items })));

    let mut chat = heard(question());
    let items = vec![picked(&[], Some("Here"))];
    let wish = chat.send("Here", Some("q"), false);
    assert_eq!(wish, Some(answer("q", Reply::Choose { items })));
}

#[test]
fn several_choices_are_sent_together() {
    let mut chat = heard(asks("q", choose(&[item("Which?", true)])));
    for at in [2, 0, 1, 1] {
        assert_eq!(chat.press("q", Press::Choice(at), ""), None);
    }
    let shown = chat.stand(true).asks.unwrap();
    assert!(shown.several && shown.step.is_none());
    let picks: Vec<_> = { shown.choices.iter() }.map(|it| it.is_picked).collect();
    assert_eq!(picks, [true, false, true]);
    assert_eq!(shown.buttons[0].label, "Send the answer");
    let items = vec![picked(&[0, 2], Some("Both"))];
    let wish = chat.send("Both", Some("q"), false);
    assert_eq!(wish, Some(answer("q", Reply::Choose { items })));
}

#[test]
fn of_several_questions_all_answers_are_shown_before_they_are_sent() {
    let items = [item("Where?", false), item("Which?", true)];
    let mut chat = heard(asks("q", choose(&items)));
    assert_eq!(chat.stand(true).asks.unwrap().step.unwrap(), "1 of 2");
    assert_eq!(chat.send("Here", Some("q"), false), None);
    // The field is for the next one now.
    assert_eq!(chat.stand(true).field.sent, 1);
    assert_eq!(presses(&chat), [Press::Back]);
    assert_eq!(chat.press("q", Press::Back, ""), None);
    assert_eq!(presses(&chat), [Press::Next]);
    assert_eq!(chat.press("q", Press::Choice(0), ""), None);
    assert_eq!(chat.press("q", Press::Choice(1), ""), None);
    assert_eq!(chat.press("q", Press::Next, ""), None);

    let shown = chat.stand(true);
    let detail = |question: &str, answer: &str| Part::Detail(question.into(), answer.into());
    let all = [detail("Where?", "Memory"), detail("Which?", "Disk")];
    let asks = shown.asks.unwrap();
    assert_eq!((&asks.parts[..], asks.step), (&all[..], None));
    assert!(!shown.field.can_send);
    assert_eq!(presses(&chat), [Press::Next, Press::Back]);
    let items = vec![picked(&[0], None), picked(&[1], None)];
    let wish = chat.press("q", Press::Next, "");
    assert_eq!(wish, Some(answer("q", Reply::Choose { items })));
}

#[test]
fn what_cannot_be_answered_here_leads_to_the_terminal() {
    let unclear = Question::Unclear {
        text: "Which?".to_owned(),
    };
    let mut touched = asks("q", permit(&[]));
    let Turn::Asks(asked) = &mut touched.turn else {
        unreachable!()
    };
    asked.can_answer = false;
    for question in [asks("q", unclear), touched] {
        let mut chat = heard(question);
        assert_eq!(presses(&chat), [Press::Terminal]);
        assert!(!chat.stand(true).field.can_send);
        assert_eq!(chat.press("q", Press::Yes, ""), None);
        assert_eq!(chat.press("q", Press::Terminal, ""), None);
    }
    let chat = heard(asks("q", permit(&[])));
    let stand = chat.stand(false);
    assert_eq!(stand.asks.unwrap().buttons, []);
    assert!(!stand.field.can_send);
}

#[test]
fn a_text_stays_in_the_field_until_the_agent_has_it() {
    let mut chat = heard(now(Turn::Working));
    assert!(chat.stand(true).can_break_off && !chat.stand(false).can_break_off);
    assert_eq!(chat.send(" ", None, false), None);
    let text = || "Go on".to_owned();
    let wish = |erase| {
        Some(Wish::Say {
            text: text(),
            erase,
        })
    };
    assert_eq!(chat.send("Go on", None, false), wish(false));
    assert_eq!(chat.send("Go on", None, false), None);
    chat.hear_of_text(Ok(TextOutcome::Unsent));
    assert_eq!(says(&chat).1, Help::Erase);
    assert_eq!(chat.stand(true).field.sent, 0);
    // Somebody sent it in the terminal.
    chat.hear_now(now(Turn::Working));
    assert_eq!(chat.stand(true).notice, None);

    assert_eq!(chat.send("Go on", None, true), wish(true));
    chat.hear_of_text(Ok(TextOutcome::Taken));
    let stand = chat.stand(true);
    assert_eq!((stand.field.sent, stand.waiting), (1, vec![text()]));
    chat.hear_entries(0, entries(&[person("Before. Go\n on")]), false);
    assert_eq!(chat.stand(true).waiting, [""; 0]);

    // The record was faster.
    assert!(chat.send("Go on", None, false).is_some());
    chat.hear_of_text(Ok(TextOutcome::Taken));
    assert_eq!(chat.stand(true).waiting, [""; 0]);
    assert!(chat.send("Test", None, false).is_some());
    chat.hear_of_text(Ok(TextOutcome::Taken));
    assert_eq!(chat.stand(true).waiting, ["Test"]);
    chat.hear_now(now(Turn::Ready));
    assert_eq!(chat.stand(true).waiting, [""; 0]);
}

#[test]
fn a_text_that_did_not_go_says_why() {
    let mut chat = heard(now(Turn::Ready));
    assert!(!chat.stand(true).can_break_off);
    for (outcome, help) in [
        (Ok(TextOutcome::NotTaken), Help::Terminal),
        (Ok(TextOutcome::Asks), Help::None),
        (Ok(TextOutcome::Command), Help::Terminal),
        (Ok(TextOutcome::Unclear), Help::Terminal),
        (Err("No network".to_owned()), Help::None),
    ] {
        assert!(chat.send("/a", None, false).is_some());
        assert_eq!(chat.stand(true).notice, None);
        chat.hear_of_text(outcome);
        assert_eq!(says(&chat).1, help);
        assert_eq!(chat.stand(true).field.sent, 0);
    }
    for turn in [Turn::Starting, Turn::Unclear] {
        chat.hear_now(now(turn));
        assert!(!chat.stand(true).field.can_send);
        assert_eq!(chat.send("a", None, false), None);
    }
}
