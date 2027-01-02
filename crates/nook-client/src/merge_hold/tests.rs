use nook_protocol::config::event::samples::sample_config;
use nook_protocol::event::samples::change;
use nook_protocol::event::{ConfigRecorded, Event, HoldBy, MergeHeld, Origin};
use nook_protocol::protocol::Request;
use nook_protocol::pull_request::HoldChange;
use nook_protocol::pull_request::event::samples::sample_merge_started;
use nook_protocol::pull_request::merger::samples::{
    sample_hold, sample_hold_of_gate, sample_in_merge_queue, sample_merged_by_nook,
    sample_task_to_merge,
};
use nook_protocol::status::TaskReport;
use nook_protocol::task::{Task, TaskState};

use super::{Said, reasons, said, title, too_late, why_not};

fn by_person() -> Event {
    sample_hold(HoldBy::Person, None)
}

#[test]
fn the_question_names_the_task() {
    let task = sample_task_to_merge([]).id;
    assert_eq!(
        title(HoldChange::Hold, task),
        "Keep nook from merging task 1 by itself?"
    );
    assert_eq!(
        title(HoldChange::Release, task),
        "Let nook merge task 1 by itself?"
    );
}

#[test]
fn a_hold_that_github_may_not_follow_says_so_before() {
    assert_eq!(too_late(&sample_task_to_merge([])), None);
    let queued = too_late(&sample_task_to_merge([sample_in_merge_queue()]));
    assert!(queued.unwrap().starts_with("The merge queue has it"));
    let sent = Event::MergeStarted(sample_merge_started());
    let sent = too_late(&sample_task_to_merge([sent]));
    assert!(sent.unwrap().starts_with("nook has sent the merge"));
}

#[test]
fn a_release_names_each_reason() {
    let task = sample_task_to_merge([sample_hold_of_gate(), by_person()]);
    let says = reasons(&task.merge_holds());
    assert_eq!(says.len(), 2, "{says:?}");
    let of_gate = says.iter().filter(|line| line.contains("src/plan.rs"));
    assert_eq!(of_gate.count(), 1, "{says:?}");
    assert!(says.contains(&"· You hold it back".to_owned()), "{says:?}");
}

#[test]
fn the_answer_says_who_merges_it_now() {
    let said =
        |change, then: Vec<Event>| said(change, &TaskReport::from(sample_task_to_merge(then)));
    assert_eq!(
        said(HoldChange::Hold, vec![by_person()]),
        Said {
            text: "nook does not merge task 1 by itself.".to_owned(),
            waits_for_you: true,
        }
    );
    let queued = said(HoldChange::Hold, vec![sample_in_merge_queue(), by_person()]);
    assert!(!queued.waits_for_you);
    assert!(queued.text.contains("the merge queue may still merge it"));
    // It came after the person had read the rest.
    assert_eq!(
        said(HoldChange::Release, vec![by_person()]),
        Said {
            text: "Something new holds task 1 back by now. You merge it, because you hold it back."
                .to_owned(),
            waits_for_you: true,
        }
    );
    assert_eq!(
        said(HoldChange::Release, vec![]),
        Said {
            text: "Nothing holds task 1 back now. nook merges it by itself.".to_owned(),
            waits_for_you: false,
        }
    );
    let mut is_off = TaskReport::from(sample_task_to_merge([]));
    is_off.merge.merger = None;
    assert_eq!(
        super::said(HoldChange::Release, &is_off).text,
        "Nothing holds task 1 back now. The settings let nook merge nothing."
    );
    let mut still_held = TaskReport::from(sample_task_to_merge([by_person()]));
    still_held.merge.merger = None;
    let still_held = super::said(HoldChange::Release, &still_held);
    assert!(still_held.text.starts_with("Something new") && !still_held.waits_for_you);
}

/// The person has not read what the lead wrote the second time.
#[test]
fn the_same_reason_again_is_a_new_one() {
    let by_lead = || sample_hold(HoldBy::Nobody, Some(Origin::Lead));
    let asked = sample_task_to_merge([by_lead()]);
    let app = "app".parse().unwrap();
    let Request::HoldMerge { held, shown, .. } =
        Request::release_merge(app, asked.id.into(), &asked.merge_holds())
    else {
        unreachable!();
    };
    assert_eq!(asked.change_merge_holds(held, &shown).len(), 1);

    let now = sample_task_to_merge([by_lead(), by_lead()]);
    assert_eq!(now.change_merge_holds(held, &shown), []);
    assert_eq!(
        said(HoldChange::Release, &TaskReport::from(now)).text,
        "Something new holds task 1 back by now. You merge it, because a lead started it or wrote \
         something for it."
    );
}

#[test]
fn what_is_not_possible_says_why() {
    let merged = sample_task_to_merge(sample_merged_by_nook());
    assert_eq!(why_not(&merged), "nook merged it.");
    let waits = Task {
        merging: Box::default(),
        state: TaskState::Queued,
        ..sample_task_to_merge([])
    };
    assert_eq!(
        why_not(&waits),
        "Task 1 has not started yet, and nook reads only then whether it merges it."
    );
    let turned_off = Event::MergeHeld(MergeHeld {
        held: true,
        by: HoldBy::Settings,
        what: None,
        ends: None,
    });
    assert_eq!(
        why_not(&sample_task_to_merge([turned_off])),
        "The settings do not ask nook to merge task 1 by itself."
    );
    let dropped = change(TaskState::Passed, TaskState::Dropped, "why");
    assert_eq!(
        why_not(&sample_task_to_merge([Event::StateChanged(dropped)])),
        "Task 1 is dropped, so it cannot be merged."
    );
    // Its run started before both settings were on.
    let config = Event::ConfigRecorded(ConfigRecorded {
        auto_merge: false,
        ..sample_config()
    });
    assert_eq!(
        why_not(&sample_task_to_merge([config])),
        "When task 1 last started, the settings did not let nook merge it. Its next run reads them \
         again."
    );
}
