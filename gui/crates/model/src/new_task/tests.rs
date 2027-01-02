use std::cell::RefCell;

use nook_protocol::protocol::samples::status::all;
use nook_protocol::protocol::{ErrorCode, Request, Response};
use nook_protocol::task::TaskState;
use nook_protocol::task::samples::task;

use super::*;
use crate::machine::tests::{Fake, Followed};

fn report(id: u64) -> TaskReport {
    TaskReport {
        id: TaskId::new(id).unwrap(),
        ..task(TaskState::Running).into()
    }
}

fn list(ids: &[u64]) -> Response {
    Response::Tasks {
        tasks: ids.iter().map(|&id| report(id)).collect(),
        next: None,
        issues: None,
        hints: Vec::new(),
        has_terminal: false,
        stop: None,
        base: None,
    }
}

fn asked(id: u64, text: &str) -> Response {
    let mut samples = all().responses.into_iter();
    let details = samples.find_map(|response| match response {
        Response::TaskDetails(details) => Some(details),
        _ => None,
    });
    let mut details = details.unwrap();
    details.task.id = TaskId::new(id).unwrap();
    text.clone_into(&mut details.asked[0].text);
    Response::TaskDetails(details)
}

fn sort_it() -> NewTask {
    NewTask::new("app".parse().unwrap(), Work::Prompt("Sort it\n".to_owned()))
}

/// How many tasks were asked for.
fn runs(fake: &Fake) -> usize {
    let requests = fake.requests().into_iter();
    requests.filter(|it| matches!(it, Request::Run(_))).count()
}

/// Makes the task, and the connection ends instead of the answer.
fn lose_the_answer(fake: &Fake, followed: &Followed) -> Sent {
    let kept = RefCell::new(None);
    fake.answer_in_turn([list(&[1])]);
    let failure = followed
        .machine
        .make_task(sort_it(), None, |sent| *kept.borrow_mut() = sent)
        .unwrap_err();
    assert!(
        failure
            .says()
            .ends_with("If the task is there already, nook opens it.")
    );
    assert_eq!(runs(fake), 1);
    kept.into_inner().unwrap()
}

#[test]
fn a_task_whose_answer_got_lost_is_not_made_twice() {
    let fake = Fake::new(Vec::new());
    let followed = Followed::new(&fake);
    let sent = lose_the_answer(&fake, &followed);

    let kept = RefCell::new(Some(sent.clone()));
    fake.answer_in_turn([list(&[1, 2, 3]), asked(2, "Another"), asked(3, "Sort it")]);
    let made = followed
        .machine
        .make_task(sort_it(), Some(sent), |sent| *kept.borrow_mut() = sent)
        .unwrap();
    assert_eq!((made.task.id.get(), made.was_there), (3, true));
    assert_eq!(made.says(), "Task 3 was made already.");
    assert_eq!(runs(&fake), 1);
    assert_eq!(kept.into_inner(), None);
}

#[test]
fn a_task_that_did_not_arrive_or_has_another_prompt_is_sent() {
    let fake = Fake::new(Vec::new());
    let followed = Followed::new(&fake);
    let sent = lose_the_answer(&fake, &followed);

    fake.answer_in_turn([list(&[1]), Response::Task(Box::new(report(2)))]);
    let made = followed
        .machine
        .make_task(sort_it(), Some(sent.clone()), |_| {});
    assert!(!made.unwrap().was_there);
    assert_eq!(runs(&fake), 2);

    let other = NewTask {
        work: Work::Prompt("Name it".to_owned()),
        ..sort_it()
    };
    fake.answer_in_turn([list(&[1, 2]), Response::Task(Box::new(report(3)))]);
    let made = followed.machine.make_task(other, Some(sent), |_| {});
    assert!(!made.unwrap().was_there);
    assert_eq!(runs(&fake), 3);
}

#[test]
fn nothing_is_kept_of_a_task_that_the_daemon_refused() {
    let fake = Fake::new(Vec::new());
    let followed = Followed::new(&fake);
    let kept = RefCell::new(None);
    fake.answer_in_turn([list(&[1]), Response::error(ErrorCode::RequestFailed, "no")]);
    let failure = followed
        .machine
        .make_task(sort_it(), None, |sent| *kept.borrow_mut() = sent)
        .unwrap_err();
    assert!(failure.is_refusal());
    assert_eq!(kept.into_inner(), None);
}
