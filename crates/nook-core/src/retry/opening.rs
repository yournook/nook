//! What the agent of an automatic retry is told.
//!
//! Nobody wrote anything for such a run, so Nook says why the task stopped and what to do about
//! it. That is recorded as what the agent got, and never as something that the user asked for.

use std::fmt::Write as _;
use std::path::Path;

use crate::config::Failure;
use crate::conversation::{self, BeforeRun};
use crate::event::{CheckOutcome, RecordedEvent};
use crate::note::end_of;
use crate::requests::Requests;
use crate::resume::record;
use crate::status::{CheckReport, TaskDetails};
use crate::task::Task;

/// How much of the end of each output of a gate the agent gets. The rest is in the log.
const OUTPUT_LIMIT: usize = 4096;

/// The two texts for an automatic retry.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Opening {
    /// For an agent that goes on in its last conversation, and remembers what it was asked.
    pub(crate) goes_on: String,
    /// For one that knows nothing about the task.
    pub(crate) starts_anew: String,
}

/// What the agent is told in the automatic retry that `events` end in, or `None` if they end in
/// another run. `task` is the task that they belong to, and `logs` its log directory.
pub(crate) fn opening(task: &Task, logs: &Path, events: &[RecordedEvent]) -> Option<Opening> {
    let BeforeRun {
        start,
        failure,
        details,
        undelivered,
    } = conversation::at_start(task, logs, events, |start| start.auto_retry)?;
    let state = start.from.as_str().replace('_', " ");
    let mut stands = vec![(
        "Where the task stands",
        format!("{state}: {}", details.task.reason),
    )];
    if let Some(failed) = failed_gates(&details) {
        stands.push(("Gates that did not pass", failed));
    }
    let undelivered = undelivered.into_iter();
    let since = undelivered.map(|asked| ("What the user asked for since you stopped", asked));

    let requests = Requests::of(&details.agent_runs);
    let parts = requests.parts().into_iter();
    let mut asked: Vec<_> = parts.map(|(name, text)| (name, text.to_owned())).collect();
    // Nook wrote most of a fix, so it is no request.
    let last = { details.agent_runs.iter().rev() }.find(|run| run.prompt.is_some());
    if let Some(fix) = last.filter(|run| !run.fix.is_empty()) {
        let prompt = fix.prompt.clone().unwrap_or_default();
        asked.push(("What the agent was asked to fix last", prompt));
    }

    let (id, branch) = (task.id, &task.branch);
    let goes_on = format!(
        "You go on with task {id}, which had stopped. Nook retries it by itself, and nobody has \
         looked at it. What you changed is still here, in this worktree and on the branch \
         {branch}.\n"
    );
    let starts_anew = format!(
        "Nook retries task {id} by itself, because it stopped, and nobody has looked at it. An \
         agent worked on it before you, in this worktree and on the branch {branch}. What it \
         changed is still here.\n"
    );
    let now = what_to_do(failure);
    Some(Opening {
        goes_on: with_parts(goes_on, stands.iter().cloned().chain(since), now),
        starts_anew: with_parts(starts_anew, asked.into_iter().chain(stands), now),
    })
}

fn with_parts(
    mut text: String,
    parts: impl Iterator<Item = (&'static str, String)>,
    now: &str,
) -> String {
    for (heading, body) in parts {
        let _ = write!(text, "\n## {heading}\n\n{}\n", body.trim_end());
    }
    text + "\n## What to do now\n\n" + now
}

fn what_to_do(failure: Option<Failure>) -> &'static str {
    match failure {
        Some(Failure::Check) => {
            "Find out why the gates did not pass, and fix the cause. Do not weaken a gate or a \
             test to make it pass. Nook runs the gates again when you are done."
        }
        Some(Failure::Timeout) => {
            "The last run ran out of time. Look at what is there and finish the work. This run \
             has a limit too, so leave out what takes long and is not needed."
        }
        Some(Failure::Agent) | None => {
            "The last run failed before the work was done. Look at what is there and finish it."
        }
    }
}

/// Each gate that did not pass, with the end of its output, or `None` if there is none.
fn failed_gates(details: &TaskDetails) -> Option<String> {
    let run = details.checked_run();
    let checks = details.checks.iter().filter(|check| check.run == run);
    let failed: Vec<String> = checks
        .filter(|check| check.result.outcome != CheckOutcome::Passed)
        .map(|check| conversation::gate(details, check) + &output(details, check))
        .collect();
    (!failed.is_empty()).then(|| failed.join("\n\n"))
}

/// The end of what `check` printed, as a quote. Nothing for a log that cannot be read: the agent
/// is told where it is.
fn output(details: &TaskDetails, check: &CheckReport) -> String {
    let mut text = String::new();
    let Some(log) = details.logs.iter().find(|log| log.step == check.step) else {
        return text;
    };
    for (name, path) in [("output", &log.stdout), ("error output", &log.stderr)] {
        // Reading a pipe that somebody has put in its place would not end.
        if !record::open(path).is_ok_and(|file| file.is_some()) {
            continue;
        }
        let (end, is_cut) = end_of(path, OUTPUT_LIMIT).unwrap_or_default();
        if !end.trim().is_empty() {
            let which = if is_cut { "The end of its" } else { "Its" };
            let end = conversation::quote(end.trim_end());
            let _ = write!(text, "\n\n{which} {name}:\n\n{end}");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    use nook_test_support::TempHome;

    use super::{OUTPUT_LIMIT, opening};
    use crate::check::event::samples::sample_result;
    use crate::config::{Failure, OnFail};
    use crate::event::{
        AgentPrompted, CheckOutcome, CheckResult, Event, ProcessGroupStarted, Retry, StateChanged,
    };
    use crate::fix::Fault;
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
        };
        [
            Event::StateChanged(step(TaskState::Preparing, Trigger::PreparationSucceeded)),
            Event::AgentPrompted(prompted),
            Event::ProcessGroupStarted(ProcessGroupStarted {
                pgid: 7,
                boot_id: "b007".to_owned(),
            }),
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
                ..sample_result()
            }));
        }
        let stop = step(TaskState::Verifying, Trigger::CheckFailed);
        events.push(Event::StateChanged(stop));
        events
    }

    /// Both texts for the agent of an automatic retry of the task that stopped at the end of
    /// `events`. `print` makes the logs of the first check.
    fn told(mut events: Vec<Event>, print: impl FnOnce([PathBuf; 2])) -> [String; 2] {
        let home = TempHome::new();
        let logs = home.path().join("logs");
        let run = task_log::run_dir(&logs, 1);
        fs::create_dir_all(&run).unwrap();
        print(["stdout", "stderr"].map(|kind| run.join(format!("check-1.{kind}"))));
        let Some(Event::StateChanged(stop)) = events.last() else {
            panic!("the task has stopped");
        };
        let start = step(stop.to, Trigger::AutoRetry).with_retry(retry(None, Vec::new()));
        events.push(Event::StateChanged(start));
        let task = Fixture::new().open().create_task(|_| created("nook/1"));
        let opening = opening(&task.unwrap(), &logs, &recorded(events)).unwrap();
        [opening.goes_on, opening.starts_anew]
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
        let [_, starts_anew] = told(events, |_| {});
        let fix = "\n## What the agent was asked to fix last\n\nSolve it\n";
        assert!(starts_anew.contains(fix), "{starts_anew}");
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
}
