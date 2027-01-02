use super::{Choice, Item, Picked, Question, Reply};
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

fn permit(for_conversation: &[&str]) -> Question {
    Question::Permit {
        operation: Operation::Command {
            command: "ls".to_owned(),
        },
        details: Vec::new(),
        for_conversation: for_conversation.iter().map(|&it| it.to_owned()).collect(),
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
        (permit(&[]), true, false, true),
        (permit(&["npm run *"]), true, true, true),
        (plan, true, false, true),
        (unclear, false, false, false),
    ] {
        assert_eq!(question.is_answered_by(&YES), yes, "{question:?}");
        assert_eq!(question.is_answered_by(&ALWAYS), always, "{question:?}");
        assert_eq!(question.is_answered_by(&NO), no, "{question:?}");
        assert!(!question.is_answered_by(&picks(&[0], None)), "{question:?}");
    }
}
