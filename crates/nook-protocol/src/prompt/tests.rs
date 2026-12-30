use std::time::UNIX_EPOCH;

use super::{Expected, NewPrompt, PromptEdit};
use crate::event::samples::{created, recorded};
use crate::event::{Event, StateChanged};
use crate::limit_wait::samples::{begins_again, waits_for_limit};
use crate::next_start::event::samples::sample_start_failed;
use crate::retry::auto::samples::will_be_retried;
use crate::task::samples::task;
use crate::task::{Task, TaskState};
use crate::transition::Trigger;

fn new(text: &str, expects: Option<Expected>) -> NewPrompt {
    NewPrompt {
        text: text.to_owned(),
        expects,
    }
}

/// A queued task that is asked `prompt`.
fn queued(prompt: Option<&str>) -> Task {
    Task {
        prompt: prompt.map(str::to_owned),
        ..task(TaskState::Queued)
    }
}

/// A task that ended in an error and runs again because of `trigger`.
fn again(trigger: Trigger) -> Task {
    again_and_then(trigger, &[])
}

/// The same task after the `steps` that follow.
fn again_and_then(trigger: Trigger, steps: &[(TaskState, Trigger)]) -> Task {
    let first = [
        (TaskState::Preparing, Trigger::PreparationFailed),
        (TaskState::Error, trigger),
    ];
    let steps = first.iter().chain(steps).map(|&(from, trigger)| {
        Event::StateChanged(StateChanged::new(from, trigger, "test".to_owned()).unwrap())
    });
    let mut events = vec![Event::TaskCreated(created("nook/1"))];
    events.extend(steps);
    let events = recorded(events);
    events.iter().fold(None, Task::after).unwrap()
}

#[test]
fn only_the_last_run_decides_whether_a_task_that_waits_is_an_automatic_retry() {
    let queued = Trigger::AutoRetryAtLimit;
    let waits = again_and_then(queued, &[(TaskState::Queued, Trigger::DependencyOpen)]);
    assert_eq!(waits.state, TaskState::Waiting);
    assert_eq!(waits.prompt_edit(), Some(PromptEdit::Add));

    let then_by_hand = [
        (TaskState::Preparing, Trigger::PreparationFailed),
        (TaskState::Error, Trigger::RetryAtLimit),
    ];
    let by_hand = again_and_then(Trigger::AutoRetry, &then_by_hand);
    assert_eq!(by_hand.state, TaskState::Queued);
    assert_eq!(by_hand.prompt_edit(), None);
}

#[test]
fn a_text_changes_a_task_that_has_not_started_and_adds_to_an_automatic_retry() {
    let runs_again = |state| Task {
        runs: 2,
        ..task(state)
    };
    let talks = Task {
        interactive: true,
        ..queued(None)
    };
    let waiting = Task {
        state: TaskState::Waiting,
        ..queued(Some("a"))
    };
    for (what, task, edit) in vec![
        ("queued", queued(Some("a")), Some(PromptEdit::Change)),
        ("waiting", waiting, Some(PromptEdit::Change)),
        ("a conversation", talks, Some(PromptEdit::Change)),
        ("the gates alone", queued(None), None),
        ("planned", will_be_retried(), Some(PromptEdit::Add)),
        (
            "waits for a slot",
            again(Trigger::AutoRetryAtLimit),
            Some(PromptEdit::Add),
        ),
        ("runs by itself", again(Trigger::AutoRetry), None),
        ("asked for", again(Trigger::RetryAtLimit), None),
        ("runs", runs_again(TaskState::Running), None),
        ("failed for good", task(TaskState::Failed), None),
        ("passed", task(TaskState::Passed), None),
    ] {
        assert_eq!(task.prompt_edit(), edit, "{what}");
    }
}

#[test]
fn the_answer_says_which_of_the_two_it_was() {
    use crate::status::TaskReport;

    let took = |task: Task| TaskReport::from(task).took_text();
    assert_eq!(took(queued(Some("a"))), PromptEdit::Change);
    assert_eq!(took(task(TaskState::Waiting)), PromptEdit::Change);
    // The run waits for a slot, or is still to come.
    assert_eq!(took(again(Trigger::AutoRetryAtLimit)), PromptEdit::Add);
    let resumed = begins_again(Trigger::ConditionMetAtLimit);
    assert_eq!(took(resumed), PromptEdit::Add);
    assert_eq!(took(will_be_retried()), PromptEdit::Add);
    assert_eq!(took(waits_for_limit(UNIX_EPOCH)), PromptEdit::Add);
}

#[test]
fn a_text_adds_to_a_resume_after_a_limit_until_that_starts() {
    let add = Some(PromptEdit::Add);
    assert_eq!(waits_for_limit(UNIX_EPOCH).prompt_edit(), add);
    let queued = begins_again(Trigger::ConditionMetAtLimit);
    assert_eq!(queued.prompt_edit(), add);
    assert!(queued.resumes_after_limit());
    let started = begins_again(Trigger::ConditionMet);
    assert_eq!(started.prompt_edit(), None);
    assert!(!started.resumes_after_limit());
    assert!(!will_be_retried().resumes_after_limit());
}

#[test]
fn a_report_says_why_nook_starts_the_task_by_itself() {
    use crate::next_start::StartReason::{AutoRetry, LimitOver};
    use crate::status::TaskReport;

    let failed_start = Task {
        start_failed: Some(sample_start_failed()),
        ..waits_for_limit(UNIX_EPOCH)
    };
    for (task, by) in [
        (will_be_retried(), Some(AutoRetry)),
        (waits_for_limit(UNIX_EPOCH), Some(LimitOver)),
        // It is tried again.
        (failed_start, Some(sample_start_failed().why)),
        (again(Trigger::AutoRetryAtLimit), Some(AutoRetry)),
        (begins_again(Trigger::ConditionMetAtLimit), Some(LimitOver)),
        (again(Trigger::RetryAtLimit), None),
        (task(TaskState::Failed), None),
    ] {
        let state = task.state;
        assert_eq!(TaskReport::from(task).started_by_nook(), by, "{state}");
    }
}

#[test]
fn a_text_that_comes_too_late_is_refused_with_what_to_do() {
    let unstarted = || Some(Expected::Unstarted(Some("a".to_owned())));
    for (task, expects, why) in vec![
        (
            task(TaskState::Preparing),
            unstarted(),
            "task 1 has started already and is preparing, so nothing was changed",
        ),
        (
            again(Trigger::RetryAtLimit),
            None,
            "task 1 has run before and is queued for a run that you asked for, so nothing was \
             changed",
        ),
        (
            queued(None),
            None,
            "task 1 runs only the gates, so no agent gets a text",
        ),
        (
            task(TaskState::Merged),
            None,
            "task 1 is merged, so nothing was changed",
        ),
        (
            task(TaskState::Dropped),
            None,
            "task 1 is dropped, and Nook does not start it by itself; `nook task resume \
             --or-retry 1 PROMPT` starts its agent with your text",
        ),
        // It started and failed while the person wrote.
        (
            will_be_retried(),
            unstarted(),
            "task 1 is failed and waits for an automatic retry now, so nothing was changed; look \
             at it again",
        ),
        (
            waits_for_limit(UNIX_EPOCH),
            unstarted(),
            "task 1 is error and waits for a resume by Nook now, so nothing was changed; look at \
             it again",
        ),
        (
            begins_again(Trigger::ConditionMetAtLimit),
            unstarted(),
            "task 1 is queued and waits for a resume by Nook now, so nothing was changed; look at \
             it again",
        ),
        (
            queued(Some("a")),
            Some(Expected::AutoRetry),
            "task 1 is queued and has not started, so nothing was changed; look at it again",
        ),
        (
            queued(Some("b")),
            unstarted(),
            "what task 1 is asked was changed meanwhile, so nothing was changed now; look at it \
             again",
        ),
    ] {
        let refused = task.take_prompt(&new("new", expects)).unwrap_err();
        assert_eq!(refused.to_string(), why);
    }
}

#[test]
fn an_empty_text_is_refused_unless_the_user_talks_to_the_agent() {
    let prompt_of = |event| match event {
        Some(Event::PromptChanged(changed)) => Some(changed.prompt),
        Some(event) => panic!("{event:?}"),
        None => None,
    };
    for empty in ["", " \n"] {
        for task in [queued(Some("a")), will_be_retried()] {
            let refused = task.take_prompt(&new(empty, None)).unwrap_err();
            assert_eq!(refused.to_string(), "the prompt is empty");
        }
        let talks = |prompt| Task {
            interactive: true,
            ..queued(prompt)
        };
        let without = talks(Some("a")).take_prompt(&new(empty, None)).unwrap();
        assert_eq!(prompt_of(without), Some(None));
        // It had none before.
        let same = talks(None).take_prompt(&new(empty, None)).unwrap();
        assert_eq!(prompt_of(same), None);
    }
    let same = queued(Some("a")).take_prompt(&new("a", None)).unwrap();
    assert_eq!(same, None);
}
