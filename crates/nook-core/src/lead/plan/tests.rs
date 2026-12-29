use std::fs;

use nook_test_support::TempHome;

use super::*;
use crate::lead::key::LeadKey;
use crate::task::{TaskState, samples};

const ONE: &str = "[[task]]\nprompt = \"a\"\n";

fn draft(project: &str, is_turned_down: bool) -> Draft {
    Draft {
        call: "call-1".to_owned(),
        project: project.parse().unwrap(),
        toml: ONE.to_owned(),
        is_turned_down,
    }
}

fn ids(numbers: &[u64]) -> Vec<TaskId> {
    let ids = numbers.iter().map(|it| TaskId::new(*it).unwrap());
    ids.collect()
}

#[test]
fn a_plan_stands_as_its_tasks_the_later_plans_and_the_person_say_in_this_order() {
    // Plans for two projects of a group. The second one of app takes the place of the first.
    let drafts = [
        draft("app", true),
        draft("api", false),
        draft("app", false),
        draft("web", true),
    ];
    let added = || PlanState::Added {
        tasks: ids(&[3, 4]),
    };
    for (number, made, expected) in [
        (1, vec![], PlanState::Replaced { by: 3 }),
        (1, ids(&[3, 4]), added()),
        (2, vec![], PlanState::Open),
        (3, vec![], PlanState::Open),
        (3, ids(&[3, 4]), added()),
        (4, vec![], PlanState::TurnedDown),
        (4, ids(&[3, 4]), added()),
    ] {
        assert_eq!(state(&drafts, number, made), expected, "{number}");
    }
    assert_eq!(replaced_by(&drafts, 5), None);
    assert_eq!(numbered(&drafts, 0), None);
    assert_eq!(numbered(&drafts, 5), None);
    assert_eq!(numbered(&drafts, 2), Some(&drafts[1]));
}

#[test]
fn only_the_same_call_of_the_same_lead_in_the_same_conversation_has_made_a_task() {
    let of = |lead: &str, conversation, call: &str| ByLead {
        lead: LeadKey::Project(lead.parse().unwrap()),
        label: "as it was called then".to_owned(),
        conversation,
        call: call.to_owned(),
        by_itself: false,
        reason: None,
        reasons: [].into(),
    };
    let made = |by_lead: Option<ByLead>| {
        let task = Task {
            id: TaskId::new(7).unwrap(),
            by_lead: by_lead.map(Box::new),
            ..samples::task(TaskState::Queued)
        };
        made_by([&task], &of("app", 2, "call-1"))
    };
    assert_eq!(made(Some(of("app", 2, "call-1"))), ids(&[7]));
    assert_eq!(made(Some(of("api", 2, "call-1"))), []);
    assert_eq!(made(Some(of("app", 1, "call-1"))), []);
    assert_eq!(made(Some(of("app", 2, "call-2"))), []);
    assert_eq!(made(None), []);
}

#[test]
fn a_size_is_in_words() {
    let mut draft = draft("app", false);
    assert_eq!(draft.size(), "1 task");
    draft.toml = ONE.repeat(2);
    assert_eq!(draft.size(), "2 tasks");
}

#[test]
fn what_is_written_is_read_again_and_what_cannot_be_read_is_not_taken_for_no_plan() {
    let home = TempHome::new();
    let file = home.path().join("conversations/1/plans.json");
    let read = read::<Draft>;
    assert_eq!(read(&file).unwrap(), []);
    let drafts = [draft("app", true), draft("api", false)];
    write(&file, &drafts).unwrap();
    assert_eq!(read(&file).unwrap(), drafts);

    fs::write(&file, "[{").unwrap();
    let error = read(&file).unwrap_err().to_string();
    assert!(error.contains("which has what the lead drafted"), "{error}");
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(read(&file).is_err());
    let error = write(&file, &drafts).unwrap_err().to_string();
    assert!(error.contains("could not write"), "{error}");
}
