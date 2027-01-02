//! What a person reads is in their language, and what nook does is the same in each.

use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use nook_app_model::action::{Do, possible, that_help};
use nook_app_model::card::{Card, Now, TimeZone, stages, standing};
use nook_app_model::nook_protocol::cause::{Cause, NeedsYou};
use nook_app_model::nook_protocol::earlier::Earlier;
use nook_app_model::nook_protocol::event::Signal;
use nook_app_model::nook_protocol::protocol::Response;
use nook_app_model::nook_protocol::protocol::samples::status::all;
use nook_app_model::nook_protocol::pull_request::{
    MergeQueue, Mergeability, PullRequestCheckOutcome, PullRequestState, Rules,
};
use nook_app_model::nook_protocol::status::TaskDetails;
use nook_app_model::nook_protocol::task::{StoppedBy, Task, TaskId, TaskState};
use nook_app_model::nook_protocol::{
    by_hand, cause, earlier, limit_wait, next_start, pull_request, task,
};
use nook_app_model::review::{Review, is_current};
use nook_app_model::status::Status;
use nook_app_model::{Failure, Follow, Machine, MachineId, NoWay, Open, TaskKey};
use nook_words::{Language, with_language};

/// Each makes another task of one.
type Change = fn(&mut Task);

/// What can be so for a task together with any of its states.
const CHANGES: &[Change] = &[
    |_| {},
    |task| task.interactive = true,
    |task| task.note = Some("Look at the name".to_owned()),
    |task| task.by_hand = Some(Box::new(by_hand::samples::sample_by_hand())),
    |task| task.start_failed = Some(next_start::event::samples::sample_start_failed()),
    |task| task.stopped_by = Some(StoppedBy::AgentTimeout),
    |task| task.limit_wait = limit_wait::samples::sample_limit_wait(),
    |task| task.push_failed = Some(pull_request::event::samples::sample_push_failed()),
    |task| task.update_conflict = Some(Box::new(earlier::event::samples::sample_conflict())),
    |task| task.update_conflict = Some(Box::new(earlier::event::samples::sample_base_conflict())),
    |task| task.earlier = vec![built_on(3, Some("c3"), None)],
    |task| task.earlier = vec![built_on(3, None, None), built_on(4, Some("c4"), None)],
    |task| task.earlier = vec![built_on(3, Some("d3"), Some(TaskState::Dropped))],
    |task| {
        task.earlier = vec![built_on(3, Some("c3"), None)];
        "approved by the user".clone_into(&mut task.reason);
    },
    |task| of_pull_request(task, PullRequestState::Open),
    |task| of_pull_request(task, PullRequestState::Closed),
    |task| of_pull_request(task, PullRequestState::Merged),
    |task| {
        of_pull_request(task, PullRequestState::Open);
        let status = task.pull_request_status.as_mut().unwrap();
        (status.mergeability, status.rules) = (Mergeability::Clean, Rules::Met);
        status.reviews.clear();
        for check in &mut status.checks {
            check.outcome = PullRequestCheckOutcome::Passed;
        }
        status.merge_queue = MergeQueue::NoQueue;
    },
];

fn built_on(task: u64, now: Option<&str>, closed: Option<TaskState>) -> Earlier {
    Earlier {
        task: TaskId::new(task).unwrap(),
        had: Some("a1".to_owned()),
        now: now.map(str::to_owned),
        closed,
    }
}

fn of_pull_request(task: &mut Task, state: PullRequestState) {
    task.pull_request = Some(pull_request::event::samples::sample_pull_request());
    let mut status = pull_request::event::samples::sample_status();
    status.state = state;
    task.pull_request_status = Some(status);
}

fn tasks() -> Vec<Task> {
    use TaskState::{
        Dropped, Error, Failed, Merged, NeedsReview, Passed, Queued, Running, Verifying, Waiting,
    };
    let mut tasks = Vec::new();
    for (previous, state) in [
        (None, Waiting),
        (None, Queued),
        (Some(Queued), Running),
        (Some(Running), Verifying),
        (Some(Verifying), NeedsReview),
        (Some(Verifying), Passed),
        (Some(NeedsReview), Passed),
        (Some(Running), Passed),
        (Some(Verifying), Failed),
        (Some(NeedsReview), Failed),
        (Some(Running), Error),
        (Some(Passed), Merged),
        (Some(Passed), Dropped),
    ] {
        for first in CHANGES {
            for second in CHANGES {
                let mut task = task::samples::task(state);
                task.previous_state = previous;
                task.commit = Some("c0ffee".to_owned());
                let reason = match state {
                    NeedsReview => "the gate test ran no test, and 2 more: nothing else",
                    Failed => "checks failed: test exited with code 1",
                    _ => "every check passed",
                };
                reason.clone_into(&mut task.reason);
                first(&mut task);
                second(&mut task);
                tasks.push(task);
            }
        }
    }
    tasks.push(limit_wait::samples::waits_for_limit(UNIX_EPOCH));
    tasks
}

/// As the daemon sends them, so in English.
fn details_of(task: &Task, sample: &TaskDetails, signals: &[Signal]) -> TaskDetails {
    let mut details = sample.clone();
    details.task.id = task.id;
    details.task.state = task.state;
    details.task.reason.clone_from(&task.reason);
    details.runs = task.runs;
    details.signals = signals.to_vec();
    let causes: Vec<Cause> = task.causes();
    details.task.needs_you = (!causes.is_empty()).then(|| {
        let actions = cause::samples::sample_needs_you().actions;
        Box::new(NeedsYou { causes, actions })
    });
    details
}

fn sample() -> TaskDetails {
    let mut responses = all().responses.into_iter();
    let details = responses.find_map(|response| match response {
        Response::TaskDetails(details) => Some(*details),
        _ => None,
    });
    details.unwrap()
}

#[test]
fn a_language_changes_no_decision() {
    let sample = sample();
    let zone = TimeZone::UTC;
    let now = Now {
        at: UNIX_EPOCH + Duration::from_hours(1),
        zone: &zone,
    };
    let tasks = tasks();
    for task in &tasks {
        let details = details_of(task, &sample, &sample.signals);
        let answers = || {
            let review = Review::of(task, &details);
            let bys = |steps: &[nook_app_model::action::Step]| {
                { steps.iter() }
                    .map(|step| (step.by, step.goes_on, step.is_small))
                    .collect::<Vec<_>>()
            };
            let needs_you = details.task.needs_you.as_deref();
            let helps = needs_you.map(|needs_you| bys(&that_help(task, needs_you, 2)));
            let status = Status::of(task, Some((&details, &review)), 1, now);
            let card = Card::of(task, now);
            let parts = |said: &str| said.split(" · ").count();
            (
                (
                    task.group(),
                    standing(task),
                    stages(task).map(|it| (it.mark, it.tone)),
                ),
                task.causes().iter().map(|it| it.kind).collect::<Vec<_>>(),
                (task.about_earlier().is_some(), task.too_early().is_some()),
                (bys(&possible(task)), bys(&review.steps), helps),
                is_current(task, &details),
                review
                    .things
                    .iter()
                    .flat_map(|it| it.whys.iter().map(|why| why.id.clone()))
                    .collect::<Vec<_>>(),
                [Do::Approve, Do::Merge, Do::Resume].map(|by| by.why_not(task).is_some()),
                (
                    status.mark,
                    status.tone,
                    parts(&status.more),
                    parts(&card.reason),
                ),
            )
        };
        let english = answers();
        assert!(english.4, "these details are of this task: {task:?}");
        for language in Language::ALL {
            let here = with_language(language, answers);
            assert_eq!(here, english, "in {} for {task:#?}", language.name());
        }
    }
    // Otherwise the tasks are not as different as they look.
    let needs_you = tasks
        .iter()
        .filter(|task| !task.causes().is_empty())
        .count();
    assert!(needs_you > 100 && needs_you < tasks.len() - 100);
}

struct Nowhere;

impl Open for Nowhere {
    fn open(&self) -> Result<UnixStream, NoWay> {
        Err(NoWay::NotRunning)
    }
}

/// Without those questions for which the daemon is asked first.
#[test]
fn the_same_is_asked_in_each_language() {
    let sample = sample();
    let id = MachineId("studio".to_owned());
    let follow = Follow { usage: false };
    let machine = Machine::follow(id.clone(), "Studio", Arc::new(Nowhere), follow, || {});
    let here = with_language(Language::Japanese, MachineId::this_computer);
    assert_eq!(here, MachineId::this_computer());
    let mut asked = 0;
    for task in &tasks() {
        let details = details_of(task, &sample, &sample.signals);
        let key = TaskKey {
            machine: id.clone(),
            project: "app".parse().unwrap(),
            task: task.id,
        };
        for by in [
            Do::Approve,
            Do::Reject,
            Do::Resume,
            Do::Recheck,
            Do::EditPrompt,
            Do::ClosePullRequest,
            Do::Talk,
            Do::Stop,
            Do::Update,
            Do::DeclineResume,
            Do::Clean,
            Do::Drop,
        ] {
            let answers = || {
                let question = machine.question(&key, task, &details, 1, by).ok()?;
                let choices = { question.choices.iter() }
                    .map(|choice| (choice.options.len(), choice.chosen, choice.begin()))
                    .collect::<Vec<_>>();
                Some((
                    question.by,
                    question.is_about(task),
                    question.is_harsh(),
                    { question.field.as_ref() }.map(|it| (it.is_needed, it.is_one_line)),
                    choices,
                    [
                        question.facts.len(),
                        question.says.len(),
                        question.warns.len(),
                    ],
                ))
            };
            let english = answers();
            asked += usize::from(english.is_some());
            for language in Language::ALL {
                let here = with_language(language, answers);
                assert_eq!(here, english, "in {} for {task:#?}", language.name());
            }
        }
    }
    assert!(asked > 1000, "{asked}");
}

#[test]
fn a_refusal_of_the_daemon_is_said_in_the_language() {
    let refusal = || Failure::from(anyhow::anyhow!("task 7 has no open pull request"));
    assert_eq!(refusal().says(), "Task 7 has no open pull request");
    let task = nook_app_model::nook_protocol::task::samples::task(TaskState::Queued);
    let (said, here) = with_language(Language::German, || (refusal(), Do::Merge.why_not(&task)));
    assert_eq!(said.says(), "Aufgabe 7 hat keinen offenen Pull Request");
    let has_none = "hat keinen offenen Pull Request";
    assert!(here.is_some_and(|why| why.ends_with(has_none)));
}
