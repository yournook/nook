use std::fs;
use std::path::PathBuf;
use std::process::Command;

use nook_test_support::TempHome;

use super::super::output::OUTPUT_LIMIT;
use super::{LONGEST_TEXT, TEXT_LIMIT, opening};
use crate::check::event::samples::sample_result;
use crate::config::{Failure, OnFail};
use crate::event::{
    AgentPrompted, AgentStarted, CheckOutcome, CheckResult, Event, Retry, RetryTakenOver,
    StateChanged,
};
use crate::fix::{Fault, said};
use crate::pull_request::closing::samples::sample_retry;
use crate::spawn;
use crate::store::fixture::{Fixture, created, recorded};
use crate::task::TaskState;
use crate::task_log;
use crate::transition::Trigger;

fn step(from: TaskState, trigger: Trigger) -> StateChanged {
    StateChanged::new(from, trigger, "it stopped".to_owned()).unwrap()
}

fn retry(prompt: Option<&str>, fix: Vec<Fault>) -> Retry {
    Retry {
        prompt: prompt.map(str::to_owned),
        agent: "plain".to_owned(),
        interactive: false,
        fix,
    }
}

/// The agent gets its prompt and starts.
fn started() -> [Event; 3] {
    let prompted = AgentPrompted {
        agent: "plain".to_owned(),
        prompt: "the whole text".to_owned(),
        anew_because: None,
    };
    [
        Event::StateChanged(step(TaskState::Preparing, Trigger::PreparationSucceeded)),
        Event::AgentPrompted(prompted),
        Event::AgentStarted(AgentStarted { pgid: 7 }),
    ]
}

fn failed(failure: Option<Failure>) -> Event {
    let stop = step(TaskState::Running, Trigger::AgentFailed);
    Event::StateChanged(stop.with_failure(failure))
}

/// The agent of a task that was created with "First" runs.
fn begun() -> Vec<Event> {
    let mut first = created("nook/1");
    (first.prompt, first.agent) = (Some("First".to_owned()), Some("plain".to_owned()));
    let mut events = vec![Event::TaskCreated(first)];
    events.extend(started());
    events
}

/// Two gates ran, and the first one failed.
fn failed_check() -> Vec<Event> {
    let mut events = begun();
    let done = step(TaskState::Running, Trigger::AgentSucceeded);
    events.push(Event::StateChanged(done));
    for (name, outcome) in [
        ("unit", CheckOutcome::Failed),
        ("fmt", CheckOutcome::Passed),
    ] {
        events.push(Event::CheckResult(CheckResult {
            name: name.to_owned(),
            outcome,
            exit_code: Some(3),
            on_fail: OnFail::Fail,
            taken_from: None,
            went_on: false,
            ..sample_result()
        }));
    }
    let stop = step(TaskState::Verifying, Trigger::CheckFailed);
    events.push(Event::StateChanged(stop));
    events
}

/// Both texts for the agent of an automatic retry of the task that stopped at the end of
/// `events`, or of a resume if that was at a limit. `print` makes the logs of the first check.
fn told(mut events: Vec<Event>, print: impl FnOnce([PathBuf; 2])) -> [String; 2] {
    let home = TempHome::new();
    let logs = home.path().join("logs");
    let run = task_log::run_dir(&logs, 1);
    fs::create_dir_all(&run).unwrap();
    print(["stdout", "stderr"].map(|kind| run.join(format!("check-1.{kind}"))));
    let Some(Event::StateChanged(stop)) = events.last() else {
        panic!("the task has stopped");
    };
    let trigger = if stop.limit_step.is_some() {
        Trigger::ConditionMet
    } else {
        Trigger::AutoRetry
    };
    let start = step(stop.to, trigger).with_retry(retry(None, Vec::new()));
    events.push(Event::StateChanged(start));
    let task = Fixture::new().open().create_task(|_| created("nook/1"));
    let opening = opening(&task.unwrap(), &logs, &recorded(events)).unwrap();
    [opening.goes_on, opening.starts_anew]
}

#[test]
fn after_a_limit_the_agent_is_told_that_it_is_over_and_not_that_it_failed() {
    let mut events = begun();
    let stop = step(TaskState::Running, Trigger::AgentFailed).waiting_for_limit(true);
    events.push(Event::StateChanged(stop));
    let [goes_on, starts_anew] = told(events, |_| {});
    for (text, says) in [
        (
            goes_on,
            "which had stopped at a usage limit. That is over now, so Nook resumes it by \
             itself, and nobody has looked at it.",
        ),
        (
            starts_anew,
            "because it had stopped at a usage limit, which is over now, and nobody has \
             looked at it.",
        ),
    ] {
        assert!(text.contains(says), "{text}");
        let to_do = "A usage limit stopped the work before it was done.";
        assert!(text.contains(to_do), "{text}");
        assert!(!text.contains("The last run failed"), "{text}");
    }
}

#[test]
fn the_agent_is_told_which_gate_failed_and_the_end_of_its_output() {
    let filler = "x".repeat(OUTPUT_LIMIT);
    let texts = told(failed_check(), |[stdout, stderr]| {
        fs::write(stdout, format!("{filler}\nassertion failed\n")).unwrap();
        fs::write(stderr, "a warning\n").unwrap();
    });
    for text in &texts {
        assert!(text.contains("failed: it stopped"), "{text}");
        assert!(text.contains("- unit exited with code 3"), "{text}");
        assert!(text.contains("The end of its output:\n\n> x"), "{text}");
        assert!(text.contains("\n> assertion failed\n"), "{text}");
        assert!(
            text.contains("Its error output:\n\n> a warning\n"),
            "{text}"
        );
        assert!(!text.contains(&filler) && !text.contains("- fmt"), "{text}");
        assert!(text.contains("fix the cause"), "{text}");
    }
    // Only an agent that goes on remembers what it was asked.
    assert!(!texts[0].contains("First"), "{}", texts[0]);
    let asked = "\n## What the user asked for\n\nFirst\n";
    assert!(texts[1].contains(asked), "{}", texts[1]);
}

/// Many gates failed, and each printed much in short lines, which the quoting makes longer.
/// The user had asked for `first`.
fn told_about_many_gates(first: String) -> [String; 2] {
    const GATES: usize = 20;
    let mut events = begun();
    if let Event::TaskCreated(created) = &mut events[0] {
        created.prompt = Some(first);
    }
    let done = step(TaskState::Running, Trigger::AgentSucceeded);
    events.push(Event::StateChanged(done));
    for gate in 1..=GATES {
        events.push(Event::CheckResult(CheckResult {
            name: format!("gate-{gate}"),
            outcome: CheckOutcome::Failed,
            on_fail: OnFail::Fail,
            taken_from: None,
            went_on: false,
            ..sample_result()
        }));
    }
    let stop = step(TaskState::Verifying, Trigger::CheckFailed);
    events.push(Event::StateChanged(stop));
    let texts = told(events, |[stdout, _]| {
        let logs = stdout.parent().unwrap();
        for gate in 1..=GATES {
            for kind in ["stdout", "stderr"] {
                let printed = format!("{}end of {gate} {kind}\n", "x\n".repeat(OUTPUT_LIMIT));
                fs::write(logs.join(format!("check-{gate}.{kind}")), printed).unwrap();
            }
        }
    });
    for text in &texts {
        for gate in 1..=GATES {
            assert!(
                text.contains(&format!("\n- gate-{gate} ")),
                "{gate}: {text}"
            );
            for kind in ["stdout", "stderr"] {
                assert!(text.contains(&format!("/check-{gate}.{kind}")), "{text}");
            }
        }
        assert!(text.contains("There was no room for more of the output."));
    }
    texts
}

#[test]
fn many_gates_with_long_output_share_the_room_that_a_program_can_be_given() {
    for text in told_about_many_gates("First".to_owned()) {
        assert!(text.len() < TEXT_LIMIT, "{}", text.len());
        for gate in 1..=20 {
            for kind in ["stdout", "stderr"] {
                let end = format!("\n> end of {gate} {kind}\n");
                assert!(text.contains(&end), "{end}: {text}");
            }
        }
    }
}

#[test]
fn what_the_user_asked_for_goes_before_the_output_of_the_gates() {
    let long = "y".repeat(TEXT_LIMIT - 16 * 1024);
    let [_, text] = told_about_many_gates(long.clone());
    assert!(text.contains(&long));
    assert!(text.contains("\n> end of 20 stderr\n"), "{text}");
    assert!(text.len() <= TEXT_LIMIT, "{}", text.len());
    assert!(text.len() > TEXT_LIMIT - 100, "{}", text.len());

    let longer = "y".repeat(TEXT_LIMIT);
    let [_, text] = told_about_many_gates(longer.clone());
    assert!(text.contains(&longer) && !text.contains("\n> "));
}

#[test]
fn output_that_is_empty_or_no_file_is_left_out() {
    let [text, _] = told(failed_check(), |[stdout, stderr]| {
        fs::write(stdout, "\n").unwrap();
        let made = spawn::output(Command::new("mkfifo").arg(stderr)).unwrap();
        assert!(made.status.success());
    });
    assert!(text.contains("- unit exited with code 3"), "{text}");
    assert!(!text.contains("utput:\n"), "{text}");
}

#[test]
fn each_kind_of_failure_has_its_own_instruction() {
    for (failure, says) in [
        (Failure::Agent, "The last run failed before"),
        (Failure::Timeout, "The last run ran out of time"),
    ] {
        let mut events = begun();
        events.push(failed(Some(failure)));
        for text in told(events, |_| {}) {
            assert!(text.contains("error: it stopped"), "{text}");
            assert!(text.contains(says), "{text}");
            assert!(!text.contains("Gates that did not pass"), "{text}");
        }
    }
}

#[test]
fn the_agent_gets_what_no_agent_got_and_a_new_one_also_the_last_fix() {
    let mut events = begun();
    events.push(failed(None));
    let resume = step(TaskState::Error, Trigger::Resume);
    let resume = resume.with_retry(retry(Some("Second"), Vec::new()));
    // Its conversation is gone, so nobody got it.
    let gone = step(TaskState::Preparing, Trigger::ConversationGone);
    events.extend([Event::StateChanged(resume), Event::StateChanged(gone)]);
    let [goes_on, starts_anew] = told(events.clone(), |_| {});
    let since = "\n## What the user asked for since you stopped\n\nSecond\n";
    assert!(goes_on.contains(since), "{goes_on}");
    assert_eq!(starts_anew.matches("Second").count(), 1, "{starts_anew}");
    assert!(!starts_anew.contains("asked to fix"), "{starts_anew}");

    let fix = step(TaskState::Failed, Trigger::Retry);
    let fix = fix.with_retry(retry(Some("Solve it"), vec![Fault::Closed]));
    events.push(Event::StateChanged(fix));
    events.extend(started());
    events.push(failed(None));
    let [_, starts_anew] = told(events.clone(), |_| {});
    let fix = "\n## What the agent was asked to fix last\n\nSolve it\n";
    assert!(starts_anew.contains(fix), "{starts_anew}");

    // Nook asks it to solve a conflict before the gates of that fix.
    events.pop();
    let ended = step(TaskState::Running, Trigger::AgentSucceeded);
    let base = "main".to_owned();
    let merge = retry(Some("Merge it"), vec![Fault::BaseConflict { base }]);
    let asked = step(TaskState::Verifying, Trigger::ConflictToSolve).with_retry(merge);
    events.extend([Event::StateChanged(ended), Event::StateChanged(asked)]);
    events.push(failed(None));
    let [_, starts_anew] = told(events, |_| {});
    assert!(starts_anew.contains(fix), "{starts_anew}");
    assert!(!starts_anew.contains("Merge it"), "{starts_anew}");
}

#[test]
fn a_long_fix_leaves_room_for_what_the_user_asked_for_and_keeps_its_end() {
    let asked = "y".repeat(LONGEST_TEXT / 2);
    // The words of the user are at the end, and each "é" has two bytes.
    let words = "\n\nmy words";
    for (fix, is_cut) in [
        (LONGEST_TEXT / 2 - words.len(), false),
        (LONGEST_TEXT - 7, true),
    ] {
        let mut events = begun();
        if let Event::TaskCreated(created) = &mut events[0] {
            created.prompt = Some(asked.clone());
        }
        events.push(failed(None));
        let start = step(TaskState::Error, Trigger::Retry);
        let text = "é".repeat(fix / 2) + words;
        let start = start.with_retry(retry(Some(&text), vec![Fault::Closed]));
        events.push(Event::StateChanged(start));
        events.extend(started());
        events.push(failed(None));

        let [_, starts_anew] = told(events, |_| {});

        assert!(starts_anew.contains(&asked));
        assert!(starts_anew.contains("é\n\nmy words\n"));
        assert_eq!(starts_anew.contains("It was too long to repeat."), is_cut);
        assert_eq!(starts_anew.contains(&text), !is_cut);
        let len = starts_anew.len();
        assert!(len < LONGEST_TEXT + 1024, "{len}");
    }
}

/// Half of a quote would look like words of Nook.
#[test]
fn a_comment_from_github_is_repeated_as_a_whole_or_only_named() {
    let asked = "y".repeat(LONGEST_TEXT / 2);
    let of_nook = "The pull request was closed. ".repeat(100);
    for (reason, is_whole) in [
        (LONGEST_TEXT / 2 - 1000, true),
        (LONGEST_TEXT / 2 + 100, false),
    ] {
        let comment = said(&sample_retry(Some(&"z".repeat(reason))));
        let mut events = begun();
        if let Event::TaskCreated(created) = &mut events[0] {
            created.prompt = Some(asked.clone());
        }
        events.push(failed(None));
        let text = of_nook.clone() + &comment;
        let start = step(TaskState::Error, Trigger::Retry);
        let start = start.with_retry(retry(Some(&text), vec![Fault::Closed]));
        events.push(Event::StateChanged(start));
        events.extend(started());
        events.push(failed(None));

        let [_, starts_anew] = told(events, |_| {});

        assert_eq!(starts_anew.contains(&comment), is_whole);
        assert_eq!(starts_anew.contains("zz"), is_whole);
        assert!(starts_anew.contains("It was too long to repeat"));
        let by = "mika, who belongs to the repository, wants the task to be done again, and wrote \
                  that in a comment on the closed pull request: https://github.com/yournook/";
        assert!(starts_anew.contains(by));
    }
}

#[test]
fn a_fix_that_changed_nothing_does_not_hide_that_a_gate_failed() {
    let mut events = failed_check();
    let fix = step(TaskState::Failed, Trigger::Fix);
    let fix = fix.with_retry(retry(Some("Solve it"), vec![Fault::Closed]));
    events.push(Event::StateChanged(fix));
    events.extend(started());
    let nothing = step(TaskState::Running, Trigger::NothingFixed);
    events.push(Event::StateChanged(nothing));
    for text in told(events, |_| {}) {
        assert!(text.contains("- unit exited with code 3"), "{text}");
        assert!(text.contains("fix the cause"), "{text}");
    }
}

/// While the automatic retries are stopped, the user can take one over that waits in the queue.
#[test]
fn a_retry_that_the_user_took_over_says_that_they_want_it_only_in_that_run() {
    let by_nook = ["Nook retries it by itself", "Nook retries task 1 by itself"];
    let by_the_user = [
        "You go on with task 1, which had stopped. The user wants you to go on now. What you",
        "The user runs task 1 again, because it stopped. An agent worked on it before you",
    ];
    let task = Fixture::new().open().create_task(|_| created("nook/1"));
    let (task, logs) = (task.unwrap(), TempHome::new());
    let texts = |events: &[Event]| {
        let opening = opening(&task, logs.path(), &recorded(events.to_vec())).unwrap();
        [opening.goes_on, opening.starts_anew]
    };
    let queued = || {
        let start = step(TaskState::Failed, Trigger::AutoRetryAtLimit);
        Event::StateChanged(start.with_retry(retry(None, Vec::new())))
    };
    let mut events = failed_check();
    events.push(queued());
    for (text, says) in texts(&events).iter().zip(by_nook) {
        assert!(text.contains(says), "{text}");
        assert!(text.contains("nobody has looked at it"), "{text}");
    }

    events.push(Event::RetryTakenOver(RetryTakenOver::default()));
    let starts = step(TaskState::Queued, Trigger::SlotFreed);
    events.push(Event::StateChanged(starts));
    for (text, says) in texts(&events).iter().zip(by_the_user) {
        assert!(text.contains(says), "{text}");
        assert!(!text.contains("by itself"), "{text}");
        assert!(!text.contains("nobody has looked at it"), "{text}");
        assert!(text.contains("- unit exited with code 3"), "{text}");
    }

    // The next one is again one of Nook.
    events.extend(started());
    events.push(failed(Some(Failure::Agent)));
    let start = step(TaskState::Error, Trigger::AutoRetry);
    let start = start.with_retry(retry(None, Vec::new()));
    events.push(Event::StateChanged(start));
    for (text, says) in texts(&events).iter().zip(by_nook) {
        assert!(text.contains(says), "{text}");
    }
}

#[test]
fn the_run_of_a_person_has_no_such_text() {
    let mut events = failed_check();
    let start = step(TaskState::Failed, Trigger::Retry).with_retry(retry(None, Vec::new()));
    events.push(Event::StateChanged(start));
    let task = Fixture::new().open().create_task(|_| created("nook/1"));
    let logs = TempHome::new();
    assert_eq!(
        opening(&task.unwrap(), logs.path(), &recorded(events)),
        None
    );
}
