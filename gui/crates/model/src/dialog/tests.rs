use nook_protocol::by_hand::samples::sample_by_hand;
use nook_protocol::event::HoldBy;
use nook_protocol::fix::FixPlan;
use nook_protocol::protocol::samples::status::all;
use nook_protocol::protocol::{ErrorCode, Request, Response};
use nook_protocol::pull_request::merger::samples::{
    sample_hold, sample_hold_of_gate, sample_in_merge_queue, sample_task_to_merge,
};
use nook_protocol::pull_request::{MergePlan, MergeTarget, numbers_of};
use nook_protocol::status::TaskDetails;
use nook_protocol::task::samples::task;

use super::*;
use crate::machine::tests::{Fake, Followed};
use crate::snapshot::{MachineId, ProjectKey};

fn details() -> TaskDetails {
    let responses = all().responses.into_iter();
    let mut found = responses.filter_map(|response| match response {
        Response::TaskDetails(details) => Some(*details),
        _ => None,
    });
    found.next().unwrap()
}

fn key() -> TaskKey {
    let project = ProjectKey {
        machine: MachineId::this_computer(),
        project: "app".parse().unwrap(),
    };
    project.task(task(TaskState::Passed).id)
}

#[test]
fn an_approval_says_what_was_not_looked_at_and_names_the_run() {
    let fake = Fake::new(Vec::new());
    let followed = Followed::new(&fake);
    let (task, details) = (task(TaskState::NeedsReview), details());
    let ask = |left| {
        followed
            .machine
            .question(&key(), &task, &details, left, Do::Approve)
    };

    let question = ask(3).unwrap();
    let count = details.signals.len();
    assert_eq!(
        question.title,
        format!("Approve task 1 with all {count} reasons?")
    );
    assert!(question.warns[0].contains(&format!("not looked at 3 of {count}")));
    assert_eq!(ask(0).unwrap().says[0], "You have looked at every reason.");

    fake.answer(Response::error(ErrorCode::RequestFailed, "no"));
    followed
        .machine
        .perform(&key(), &question, &Given::default())
        .unwrap_err();
    let requests = fake.requests();
    let [Request::DecideTask { run, .. }] = &requests[..] else {
        panic!("{requests:?}");
    };
    assert_eq!(*run, Some(details.runs));
}

#[test]
fn a_rejection_without_a_reason_is_not_sent() {
    let fake = Fake::new(Vec::new());
    let followed = Followed::new(&fake);
    let task = task(TaskState::NeedsReview);
    let question = followed
        .machine
        .question(&key(), &task, &details(), 0, Do::Reject);
    let given = Given {
        text: " \n".to_owned(),
        chosen: Vec::new(),
    };
    let failure = followed.machine.perform(&key(), &question.unwrap(), &given);
    assert!(failure.unwrap_err().says().starts_with("Say why"));
    assert_eq!(fake.requests().len(), 0);
}

/// A person can leave a question open for hours, and the task goes on in another app.
#[test]
fn a_question_is_answered_only_about_the_task_that_it_was_asked_about() {
    let now = task(TaskState::Passed);
    let fake = Fake::new(vec![now.clone()]);
    let followed = Followed::new(&fake);
    followed.with_tasks();
    fake.answer(Response::error(ErrorCode::RequestFailed, "no"));
    let perform = |seen: &Task, runs: u32, by: Do| {
        let details = TaskDetails { runs, ..details() };
        let machine = &followed.machine;
        let question = machine.question(&key(), seen, &details, 0, by).unwrap();
        machine.perform(&key(), &question, &Given::default())
    };
    let all = [Do::Drop, Do::Clean, Do::Resume, Do::Update, Do::Stop];
    let seen = [
        Task {
            state: TaskState::Failed,
            ..now.clone()
        },
        Task {
            commit: Some("before".to_owned()),
            ..now.clone()
        },
        // It went on and came back.
        Task {
            state_event: now.state_event + 1,
            ..now.clone()
        },
    ];
    for by in all {
        for seen in &seen {
            let failure = perform(seen, now.runs, by).unwrap_err();
            assert!(failure.asks_anew(), "{by:?}");
            assert_eq!(
                failure.says(),
                "The task has gone on since you opened this."
            );
        }
        // The details were read in the run before.
        assert!(perform(&now, now.runs + 1, by).unwrap_err().asks_anew());
    }
    assert_eq!(fake.requests().len(), 0);

    for by in all {
        let failure = perform(&now, now.runs, by).unwrap_err();
        assert!(failure.is_refusal() && !failure.asks_anew(), "{by:?}");
    }
    assert_eq!(fake.requests().len(), all.len());
}

/// Protects `docs/task-model.md#what-you-decide-is-about-the-run-that-you-saw`.
/// The app can hear of the other run only after the daemon refused.
#[test]
fn each_answer_names_the_run_that_was_seen_and_asks_anew_if_there_is_another() {
    let pull_request = serde_json::from_value(serde_json::json!({
        "url": "https://github.com/yournook/app/pull/40", "number": 40, "title": "x",
        "base": "main", "commit": "c0de", "draft": false,
    }));
    let of = |state| Task {
        runs: 3,
        ..task(state)
    };
    let queued = Task {
        runs: 1,
        ..task(TaskState::Queued)
    };
    let open = Task {
        pull_request: Some(pull_request.unwrap()),
        ..of(TaskState::Passed)
    };
    let typed = Given {
        text: "Too slow".to_owned(),
        chosen: vec![0],
    };
    let plan = FixPlan {
        pull_request: None,
        faults: Vec::new(),
        prompt: "Fix it.".to_owned(),
        ignored_comments: 0,
        as_of: 30,
    };
    for (by, seen) in vec![
        (Do::Approve, of(TaskState::NeedsReview)),
        (Do::Reject, of(TaskState::NeedsReview)),
        (Do::Talk, of(TaskState::Failed)),
        (Do::Stop, of(TaskState::Running)),
        (Do::Change, queued.clone()),
        (Do::EditPrompt, queued),
        (Do::Fix, of(TaskState::Failed)),
        (Do::Resume, of(TaskState::Failed)),
        (Do::Retry, of(TaskState::Failed)),
        (Do::DeclineResume, of(TaskState::Error)),
        (Do::Recheck, of(TaskState::Failed)),
        (Do::Update, of(TaskState::Passed)),
        (Do::ClosePullRequest, open),
        (Do::Clean, of(TaskState::Passed)),
        (Do::Drop, of(TaskState::Failed)),
    ] {
        let fake = Fake::new(Vec::new());
        let followed = Followed::new(&fake);
        let details = TaskDetails {
            runs: seen.runs,
            ..details()
        };
        let machine = &followed.machine;
        if by == Do::Fix {
            fake.answer_in_turn([Response::FixPlan(Box::new(plan.clone()))]);
        }
        let says = "task 1 ran again since you looked at it";
        fake.answer(Response::error(
            ErrorCode::TaskRanAgain {
                last: seen.runs + 1,
            },
            says,
        ));
        let question = machine.question(&key(), &seen, &details, 0, by).unwrap();

        let failure = machine.perform(&key(), &question, &typed).unwrap_err();

        assert!(failure.asks_anew() && failure.is_refusal(), "{by:?}");
        assert_eq!(failure.says(), "Task 1 ran again since you looked at it");
        let sent = serde_json::to_value(fake.requests().last().unwrap()).unwrap();
        assert_eq!(sent["run"].as_u64(), Some(seen.runs.into()), "{by:?}");
    }
}

/// Something else could be there by then.
#[test]
fn a_merge_is_the_one_that_was_shown_with_the_chosen_method() {
    let fake = Fake::new(Vec::new());
    let followed = Followed::new(&fake);
    let plan = MergePlan {
        target: MergeTarget {
            repository: "yournook/app".to_owned(),
            number: 40,
            base: "main".to_owned(),
            commit: "c0ffee".to_owned(),
            into_queue: false,
        },
        title: "Fix it".to_owned(),
        checks: 2,
        reviews: Vec::new(),
        methods: vec![MergeMethod::Merge, MergeMethod::Squash],
    };
    fake.answer(Response::MergePlan(Box::new(plan.clone())));
    let task = task(TaskState::Passed);
    let question = followed
        .machine
        .question(&key(), &task, &details(), 0, Do::Merge);
    let question = question.unwrap();
    assert_eq!(question.title, "Merge pull request #40?");
    assert_eq!(question.warns, ["A merge cannot be undone."]);

    let given = Given {
        text: String::new(),
        chosen: vec![1],
    };
    fake.answer(Response::error(ErrorCode::RequestFailed, "no"));
    followed
        .machine
        .perform(&key(), &question, &given)
        .unwrap_err();
    let requests = fake.requests();
    let Some(Request::MergePullRequest { target, method, .. }) = requests.last() else {
        panic!("{requests:?}");
    };
    assert_eq!((target, *method), (&plan.target, Some(MergeMethod::Squash)));
}

fn merge_by(methods: &[MergeMethod]) -> Question {
    let plan = MergePlan {
        target: MergeTarget {
            repository: "yournook/app".to_owned(),
            number: 40,
            base: "main".to_owned(),
            commit: "c0ffee".to_owned(),
            into_queue: false,
        },
        title: "Fix it".to_owned(),
        checks: 2,
        reviews: Vec::new(),
        methods: methods.to_vec(),
    };
    merge(&task(TaskState::Passed), plan)
}

#[test]
fn the_only_way_to_merge_is_named_and_cannot_be_changed() {
    let question = merge_by(&[MergeMethod::Squash]);
    assert_eq!(question.choices, []);
    let how = question.facts.iter().find(|fact| fact.name == "How");
    assert_eq!(how.unwrap().value, "Squashed into one commit");
}

#[test]
fn of_several_ways_to_merge_only_one_is_shown_until_the_person_changes_it() {
    let question = merge_by(&[MergeMethod::Merge, MergeMethod::Squash, MergeMethod::Rebase]);
    let [how] = &question.choices[..] else {
        panic!("{:?}", question.choices);
    };
    let begins = how.begin();
    assert_eq!((begins.chosen, begins.is_open), (0, false));
    assert_eq!(how.options[begins.chosen], "As a merge commit");

    let open = how.change(begins);
    assert_eq!((open.chosen, open.is_open), (0, true));

    // It is the one way then, and the one that is sent.
    let changed = how.pick(1);
    assert_eq!((changed.chosen, changed.is_open), (1, false));
    let given = Given {
        text: String::new(),
        chosen: vec![changed.chosen],
    };
    assert_eq!(question.chosen(Chooses::Method, &given).unwrap().1, 1);
    // The next question begins as the repository says.
    assert_eq!(how.begin(), begins);
}

/// There is room for them, and each of them is as usual as the others.
#[test]
fn another_choice_shows_all_of_its_options() {
    let question = change(&task(TaskState::Queued));
    let priority = &question.choices[0];
    assert!(priority.begin().is_open && priority.pick(2).is_open);
}

#[test]
fn a_recheck_of_a_rewritten_branch_names_what_is_lost_and_is_harsh() {
    let task = task(TaskState::NeedsReview);
    let mut details = details();
    let mut found = sample_by_hand();
    details.task.by_hand = Some(Box::new(found.clone()));
    let now = WorktreeNow {
        uncommitted: vec!["a.rs".to_owned()],
        ..WorktreeNow::default()
    };
    details.worktree_now = Some(now);
    let question = recheck(&task, &details);
    assert!(question.is_harsh());
    assert_eq!(question.says[0], "The branch was rewritten.");
    assert!(
        question.facts[0]
            .value
            .contains("ba5eba1 Correct the name (Ada)")
    );
    let lost = "Not in the branch anymore, so the task loses them:\n  c0ffee Add the name (Ada)";
    let way = "Not committed, so the gates cannot start: a.rs";
    assert_eq!(question.warns, [lost, way]);

    (found.lost, found.from_base) = (Vec::new(), false);
    details.task.by_hand = Some(Box::new(found));
    details.worktree_now = None;
    let question = recheck(&task, &details);
    assert!(!question.is_harsh() && question.warns.is_empty());
    assert_eq!(question.says[0], "1 commit by you.");
}

/// What is asked about it, and what the daemon is asked once the person has agreed.
fn asked_and_sent(task: &Task, by: Do) -> (Question, String, Request) {
    let fake = Fake::new(Vec::new());
    let followed = Followed::new(&fake);
    let machine = &followed.machine;
    let question = machine.question(&key(), task, &details(), 0, by).unwrap();
    fake.answer(Response::Task(Box::new(TaskReport::from(task.clone()))));
    let said = machine.perform(&key(), &question, &Given::default());
    let request = fake.requests().pop().unwrap();
    (question, said.unwrap(), request)
}

#[test]
fn a_hold_says_what_it_does_and_when_it_comes_too_late() {
    let task = sample_task_to_merge([]);
    let (question, _, request) = asked_and_sent(&task, Do::HoldMerge);
    assert_eq!(question.title, "Keep nook from merging task 1 by itself?");
    assert_eq!(
        question.says,
        ["It waits for you then. You can merge it, or let nook do it again."]
    );
    assert!(question.warns.is_empty() && !question.is_harsh());
    assert!(matches!(request, Request::HoldMerge { task, held: true, .. } if task == key().task));

    let queued = sample_task_to_merge([sample_in_merge_queue()]);
    let (question, ..) = asked_and_sent(&queued, Do::HoldMerge);
    assert_eq!(
        question.says,
        ["If GitHub does not merge it, it waits for you."]
    );
    assert_eq!(
        question.warns,
        ["The merge queue has it already and may still merge it. Only GitHub can take it out."]
    );

    let held = sample_task_to_merge([sample_hold(HoldBy::Person, None)]);
    assert!(Do::HoldMerge.why_not(&held).is_some());
    let said = merge_hold::said(HoldChange::Hold, &TaskReport::from(held));
    assert_eq!(said, "nook does not merge task 1 by itself.");
}

#[test]
fn letting_nook_merge_names_every_hold_and_ends_only_those() {
    let task = sample_task_to_merge([sample_hold(HoldBy::Person, None), sample_hold_of_gate()]);
    let (question, said, request) = asked_and_sent(&task, Do::LetNookMerge);
    assert_eq!(question.title, "Let nook merge task 1 by itself?");
    assert_eq!(
        question.says[..3],
        [
            "It waits for you because:",
            "· You hold it back",
            "· Files changed after a gate was interrupted (src/plan.rs, src/invoice.rs and 1 more)",
        ]
    );
    assert!(question.says[3].starts_with("Look at the changes first."));
    assert!(
        said.starts_with("Something new holds task 1 back"),
        "{said}"
    );
    assert_eq!(numbers_of(&task.merge_holds()).len(), 2);
    let Request::HoldMerge {
        run, held, shown, ..
    } = request
    else {
        panic!("{request:?}");
    };
    assert_eq!((held, run), (false, Some(details().runs)));
    assert_eq!(shown, numbers_of(&task.merge_holds()));
}
