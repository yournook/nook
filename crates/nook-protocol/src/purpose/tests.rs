use super::Purpose;
use crate::event::Retry;
use crate::event::samples::{change, created};
use crate::fix::Fault;
use crate::limit_wait::LimitStep;
use crate::task::TaskState;

fn retry(fix: Vec<Fault>) -> Retry {
    Retry {
        prompt: None,
        agent: "a".to_owned(),
        interactive: false,
        fix,
    }
}

#[test]
fn a_fix_says_what_it_was_for() {
    let gate = || Fault::GateNotPassed {
        name: "test".to_owned(),
    };
    let ci = || Fault::CheckFailed {
        name: "build".to_owned(),
    };
    let base = || "main".to_owned();
    for (faults, purpose) in [
        (vec![], Purpose::Retry),
        (vec![gate(), gate()], Purpose::FixGate),
        (vec![ci()], Purpose::FixCi),
        (
            vec![Fault::ChangesRequested { by: Vec::new() }],
            Purpose::FixReview,
        ),
        (
            vec![
                Fault::Conflict { base: base() },
                Fault::EarlierConflict { tasks: base() },
            ],
            Purpose::FixConflict,
        ),
        (vec![Fault::Closed], Purpose::FixClosed),
        (vec![gate(), ci()], Purpose::FixSeveral),
    ] {
        let mut change = change(TaskState::Failed, TaskState::Queued, "");
        change.retry = Some(retry(faults.clone()));
        assert_eq!(Purpose::of(&change), purpose, "{faults:?}");
    }
}

/// #607 names what a run can be started for: "first run, retry, resume, fix of a review, fix of
/// CI, automatic retry".
#[test]
fn who_began_a_run_comes_before_what_it_repeats() {
    let mut by_person = change(TaskState::Error, TaskState::Queued, "");
    by_person.retry = Some(retry(vec![Fault::Closed]));
    let mut auto_retry = by_person.clone();
    auto_retry.auto_retry = true;
    assert_eq!(Purpose::of(&auto_retry), Purpose::AutoRetry);
    let mut after_limit = by_person.clone();
    after_limit.limit_step = Some(LimitStep::Over);
    assert_eq!(Purpose::of(&after_limit), Purpose::AfterLimit);

    by_person.retry = Some(retry(Vec::new()));
    by_person.resumes = true;
    assert_eq!(Purpose::of(&by_person), Purpose::Resume);
    by_person.retry.as_mut().unwrap().interactive = true;
    assert_eq!(Purpose::of(&by_person), Purpose::Talk);

    let mut by_nook = change(TaskState::Verifying, TaskState::Running, "");
    by_nook.retry = Some(retry(Vec::new()));
    assert_eq!(Purpose::of(&by_nook), Purpose::FixConflict);
}

#[test]
fn the_first_run_is_a_conversation_if_the_user_talks() {
    let mut first = created("nook/1");
    assert_eq!(Purpose::of_first(&first), Purpose::First);
    first.interactive = true;
    assert_eq!(Purpose::of_first(&first), Purpose::Talk);
}
