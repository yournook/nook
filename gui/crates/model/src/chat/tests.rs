use std::fmt::Debug;

use nook_protocol::chat::{
    CallEnd, Choice as Option_, Covered, Detail, Done, EntryKind, Item, Picked,
};
use nook_protocol::operation::Operation;

use super::*;

fn now(turn: Turn) -> ChatNow {
    ChatNow {
        recording: "r".to_owned(),
        turn,
        has_unsent_text: false,
    }
}

fn asks(id: &str, question: Question) -> ChatNow {
    now(Turn::Asks(Box::new(Asked {
        id: id.to_owned(),
        can_answer: true,
        subagent: None,
        question,
    })))
}

fn heard(now: ChatNow) -> Chat {
    let mut chat = Chat::default();
    chat.hear_now(now);
    chat
}

fn entries(kinds: &[EntryKind]) -> Vec<Entry> {
    entries_from(0, kinds)
}

fn entries_from(first: u64, kinds: &[EntryKind]) -> Vec<Entry> {
    let entries = kinds.iter().zip(first..).map(|(what, number)| Entry {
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

fn commands(rule: &str) -> Covered {
    let rule = Some(rule.to_owned());
    Covered::Commands { rule }
}

fn permit(for_conversation: &[Covered]) -> Question {
    Question::Permit {
        operation: command("rm\u{202e} a\nls"),
        details: vec![Detail {
            name: "description".to_owned(),
            text: "Clean".to_owned(),
        }],
        for_conversation: for_conversation.to_vec(),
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

fn main(chat: &Chat) -> Option<Press> {
    let buttons = chat.stand(true).asks.unwrap().buttons;
    let mut main = buttons.iter().filter(|button| button.is_main);
    let first = main.next();
    assert_eq!(main.next(), None);
    first.map(|button| button.press)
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

    chat.hear_entries(1, entries_from(1, &[person("B")]), false);
    let text = "B".to_owned();
    let changed = chat.rows(first.version);
    assert_eq!(
        (changed.keeps, changed.rows),
        (1, vec![Row::Person { text }])
    );
    assert!(!chat.stand(true).has_earlier);

    chat.hear_entries(0, Vec::new(), false);
    assert_eq!(chat.rows(changed.version).keeps, 0);

    // Of a long conversation only the last ones come.
    chat.hear_entries(0, entries_from(70, &[person("a"), person("b")]), true);
    let first = chat.rows(0);
    chat.hear_entries(71, entries_from(71, &[person("B"), person("C")]), true);
    let changed = chat.rows(first.version);
    assert_eq!((changed.keeps, changed.rows.len()), (1, 2));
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
    let chat = heard(asks("q", permit(&[commands("npm run *"), commands("ls")])));
    let asks = chat.stand(true).asks.unwrap();
    let detail = Part::Detail("description".to_owned(), "Clean".to_owned());
    let shown = [Part::Code("rm\\u{202e} a\nls".to_owned()), detail];
    assert_eq!(asks.parts, shown);
    let covers = asks.buttons[1].about.as_deref().unwrap();
    assert!(covers.contains("npm run *") && covers.contains("ls"));
    let tool = |rule: Option<&str>| Covered::Tool {
        name: "WebFetch".to_owned(),
        rule: rule.map(str::to_owned),
    };
    for (covered, says) in [
        (
            Covered::Commands { rule: None },
            "Every command in the shell",
        ),
        (tool(None), "Every use of WebFetch"),
        (tool(Some("domain:a.b")), "WebFetch: domain:a.b"),
    ] {
        let asks = heard(super::tests::asks("q", permit(&[covered])))
            .stand(true)
            .asks;
        assert_eq!(asks.unwrap().buttons[1].about.as_deref(), Some(says));
    }
    let all = [Press::Yes, Press::YesForConversation, Press::No];
    assert_eq!(presses(&chat), all);
    assert_eq!(main(&chat), Some(Press::Yes));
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
    let mut is_sent = heard(asks("new", permit(&[])));
    is_sent.press("new", Press::Yes, "");
    is_sent.hear_now(now(Turn::Unclear));
    assert_eq!(is_sent.stand(true).says, Some("Sending your answer"));
    is_sent.hear_of_answer(&yes, Ok(AnswerOutcome::NotTaken));
    let unclear = is_sent.stand(true).says.unwrap();
    assert!(unclear.contains("in the terminal"), "{unclear}");
    assert!(!stand.field.can_send);
    assert_eq!(chat.press("new", Press::Yes, ""), None);
    assert_eq!(chat.send("no", Some("new"), false), None);

    for (outcome, said) in [
        (AnswerOutcome::Taken, "Allowed"),
        (
            AnswerOutcome::NotTaken,
            "The agent has not confirmed the answer yet",
        ),
        (AnswerOutcome::AlreadyAnswered, "This was already answered"),
        (AnswerOutcome::InTerminal, "Answer in the terminal"),
    ] {
        chat.hear_of_answer(&yes, Ok(outcome));
        assert_eq!(says(&chat).0, said);
    }
    chat.hear_of_answer(&yes, Err("The network is gone".to_owned()));
    assert_eq!(says(&chat), ("The network is gone".to_owned(), Help::None));
    // The next question begins anew.
    chat.hear_now(asks("newer", permit(&[commands("ls")])));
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
    assert_eq!(main(&chat), None);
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
    assert_eq!(main(&chat), Some(Press::Next));
    let items = vec![picked(&[0], None), picked(&[1], None)];
    let wish = chat.press("q", Press::Next, "");
    assert_eq!(wish, Some(answer("q", Reply::Choose { items })));
}

#[test]
fn a_question_of_a_subagent_says_so_first() {
    let mut question = asks("q", permit(&[]));
    let Turn::Asks(asked) = &mut question.turn else {
        unreachable!()
    };
    asked.subagent = Some("general\npurpose".to_owned());
    let of_agent = heard(asks("q", permit(&[]))).stand(true).asks.unwrap();
    let mut asks = heard(question).stand(true).asks.unwrap();
    let who = asks.parts.remove(0);
    let subagent = Part::Detail("Subagent".to_owned(), "general purpose".to_owned());
    assert_eq!((who, asks), (subagent, of_agent));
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
            recording: "r".to_owned(),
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

#[test]
fn a_text_that_another_program_of_the_agent_may_have_stays_in_the_field() {
    let mut chat = heard(now(Turn::Ready));
    assert!(chat.send("Go on", None, false).is_some());
    chat.hear_of_text(Ok(TextOutcome::OtherProgram));
    assert!(says(&chat).0.contains("Look whether it has the text"));
    assert_eq!(chat.stand(true).field.sent, 0);
}

/// Such a character could hide a part of what a person allows, or reorder it.
#[track_caller]
fn assert_plain(shown: &impl Debug) {
    // `Debug` escapes what nobody sees. What the model has escaped has its own `\\` then.
    let shown = format!("{shown:?}");
    let left = shown.replace("\\\\", "");
    for raw in ["\\u{", "\\r", "\\0", "\\t"] {
        assert!(!left.contains(raw), "{raw}: {shown}");
    }
    assert!(shown.contains("rm"), "{shown}");
}

#[test]
fn what_an_agent_says_never_hides_or_reorders_anything() {
    let odd = || "rm \u{202e}a\u{1b}[8m\r\u{2066}\0b\u{9b}".to_owned();
    // What a person allows has nothing that they do not see.
    let hidden = || odd() + "\u{200b}";
    let option = Option_ {
        label: odd(),
        about: odd(),
    };
    let choose = Question::Choose {
        items: vec![Item {
            header: odd(),
            text: odd(),
            options: vec![option],
            several: false,
        }],
    };
    let for_conversation = vec![
        commands(&hidden()),
        Covered::Tool {
            name: hidden(),
            rule: Some(hidden()),
        },
        Covered::Tool {
            name: hidden(),
            rule: None,
        },
    ];
    let permit = Question::Permit {
        operation: command(&hidden()),
        details: vec![Detail {
            name: hidden(),
            text: hidden(),
        }],
        for_conversation,
    };
    let (plan, unclear) = (
        Question::Plan { text: odd() },
        Question::Unclear { text: odd() },
    );
    for question in [choose, permit, plan, unclear] {
        let mut asked = asks("q", question);
        let Turn::Asks(it) = &mut asked.turn else {
            unreachable!()
        };
        it.subagent = Some(hidden());
        assert_plain(&heard(asked).stand(true));
    }

    let done = |operation| Done {
        operation,
        end: None,
    };
    let operations = vec![
        done(command(&odd())),
        done(Operation::Edit { paths: vec![odd()] }),
        done(Operation::Other {
            name: odd(),
            input: odd().into(),
        }),
    ];
    for entry in [
        EntryKind::Person { text: odd() },
        EntryKind::Agent { text: odd() },
        EntryKind::Agent {
            text: format!(
                "# {0}\n- `{0}` **{0}** [{0}]({0})\n```\n{0}\n```\n|{0}|\n|-|\n|{0}|",
                odd()
            ),
        },
        EntryKind::Did { operations },
        EntryKind::Answered {
            question: odd(),
            answer: Some(odd()),
        },
        EntryKind::Planned {
            text: odd(),
            is_approved: true,
        },
    ] {
        assert_plain(&Row::of(entry));
    }

    // A pasted text of the person can have such characters too.
    let mut chat = heard(now(Turn::Ready));
    assert!(chat.send(&odd(), None, false).is_some());
    chat.hear_of_text(Ok(TextOutcome::Taken));
    assert_plain(&chat.stand(true));
}
