use super::{Choice, Covered, Item, Picked, Question, Reply};
use crate::Operation;

fn item(several: bool) -> Item {
    let choice = |label: &str| Choice {
        label: label.to_owned(),
        about: String::new(),
    };
    Item {
        header: "Checks".to_owned(),
        text: "Which checks?".to_owned(),
        options: vec![choice("Unit"), choice("Lint")],
        several,
    }
}

fn picks(options: &[usize], own: Option<&str>) -> Reply {
    Reply::Choose {
        items: vec![Picked {
            options: options.to_vec(),
            own: own.map(str::to_owned),
        }],
    }
}

fn permit(for_conversation: Vec<Covered>) -> Question {
    Question::Permit {
        operation: Operation::Command {
            command: "ls".to_owned(),
        },
        details: Vec::new(),
        for_conversation,
    }
}

const YES: Reply = Reply::Yes {
    for_conversation: false,
};
const ALWAYS: Reply = Reply::Yes {
    for_conversation: true,
};
const NO: Reply = Reply::No { why: String::new() };

#[test]
fn each_part_of_a_question_gets_one_answer_and_several_only_where_they_are_asked_for() {
    let asks = |several| Question::Choose {
        items: vec![item(several)],
    };
    let cases = [
        (picks(&[1], None), true, true),
        (picks(&[], Some("Both")), true, true),
        (picks(&[0, 1], None), false, true),
        (picks(&[0], Some("and mine")), false, true),
        (picks(&[], None), false, false),
        (picks(&[], Some(" \n")), false, false),
        (picks(&[0], Some("")), false, false),
        (picks(&[2], None), false, false),
        (picks(&[1, 0], None), false, false),
        (picks(&[0, 0], None), false, false),
        (Reply::Choose { items: Vec::new() }, false, false),
        (YES, false, false),
        (NO, true, true),
    ];
    for (reply, one, several) in cases {
        assert_eq!(asks(false).is_answered_by(&reply), one, "{reply:?}");
        assert_eq!(asks(true).is_answered_by(&reply), several, "{reply:?}");
    }
}

#[test]
fn a_yes_covers_no_more_than_what_was_offered() {
    let plan = Question::Plan {
        text: "1. Count".to_owned(),
    };
    let unclear = Question::Unclear {
        text: "Which?".to_owned(),
    };
    for (question, yes, always, no) in [
        (permit(vec![]), true, false, true),
        (
            permit(vec![Covered::Commands { rule: None }]),
            true,
            true,
            true,
        ),
        (plan, true, false, true),
        (unclear, false, false, false),
    ] {
        assert_eq!(question.is_answered_by(&YES), yes, "{question:?}");
        assert_eq!(question.is_answered_by(&ALWAYS), always, "{question:?}");
        assert_eq!(question.is_answered_by(&NO), no, "{question:?}");
        assert!(!question.is_answered_by(&picks(&[0], None)), "{question:?}");
    }
}

#[test]
fn each_question_has_the_answer_that_the_agent_is_told() {
    let questions = Question::Choose {
        items: vec![item(true), item(false)],
    };
    let reply = Reply::Choose {
        items: vec![
            Picked {
                options: vec![0, 1],
                own: Some(" Mine\n".to_owned()),
            },
            Picked {
                options: vec![1],
                own: None,
            },
        ],
    };
    let told = ["Unit, Lint, Mine", "Lint"];
    let told = told.map(|answer| ("Which checks?".to_owned(), answer.to_owned()));
    assert_eq!(questions.answers(&reply), told);
    assert_eq!(questions.answers(&NO), []);
    assert_eq!(permit(vec![]).answers(&reply), []);
}
