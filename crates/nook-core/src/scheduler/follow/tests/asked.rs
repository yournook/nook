//! Tests of what a pull request says about the runs of its task. The agent runs its
//! prompt, so a prompt is a shell script.

use serde_json::Value;

use super::*;
use crate::issue::Issue;
use crate::note::FORM;
use crate::scheduler::{NewTask, Work};

impl Fixture {
    /// Lets the agent of task 1 run `script`, or else its first prompt, until it passes.
    async fn retry(&self, script: Option<&str>) {
        let script = script.map(str::to_owned);
        let retried = self.scheduler.retry(project(), id(1), script, None);
        retried.await.unwrap();
        let task = self.scheduler.wait(&project(), id(1)).await.unwrap();
        assert_eq!(task.state, TaskState::Passed, "{}", task.reason);
    }

    /// Opens the pull request of task 1, and returns the text that GitHub got. It is the
    /// one that the dialog shows.
    async fn opened(&self) -> String {
        let plan = self.scheduler.plan_pull_request(project(), id(1));
        let shown = plan.await.unwrap().body;
        self.push(id(1)).await;
        let requests = self.github.pull_requests();
        assert_eq!(requests.len(), 1);
        let request: Value = serde_json::from_str(&requests[0]).unwrap();
        assert_eq!(request["body"], shown);
        shown
    }
}

/// The text of a pull request with `runs` after what Nook checked.
fn with(runs: &str) -> String {
    format!("Checked by Nook:\n\n- gates: ✓ test\n- approved: nothing needed a person\n{runs}")
}

fn block(heading: &str, text: &str) -> String {
    format!("\n<details>\n<summary>{heading}</summary>\n\n{text}\n\n</details>\n")
}

#[tokio::test]
async fn a_task_that_ran_once_has_its_prompt() {
    let fixture = Fixture::new();
    fixture.run("echo mine > code").await;

    let prompt = block("Prompt", "echo mine > code");
    assert_eq!(fixture.opened().await, with(&prompt));
}

#[tokio::test]
async fn a_conversation_that_changed_nothing_leaves_the_gates_of_the_run_before() {
    let fixture = Fixture::new();
    fixture.run("echo mine > code").await;
    fixture.talk().await;
    let task = fixture.say("true").await;
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);

    let text = fixture.opened().await;
    assert!(text.contains("- gates: ✓ test\n"), "{text}");
}

#[tokio::test]
async fn a_retry_with_the_same_prompt_has_it_once() {
    let fixture = Fixture::new();
    let tried = fixture.home.path().join("tried");
    let script = format!("mkdir '{}' && exit 3; echo mine > code", tried.display());
    assert_eq!(fixture.run(&script).await.state, TaskState::Error);
    fixture.retry(None).await;

    let prompt = block("Prompt of runs 1 and 2", &script);
    let expected = with(&format!("- runs: 2\n{prompt}"));
    assert_eq!(fixture.opened().await, expected);
}

#[tokio::test]
async fn a_retry_with_another_prompt_has_that_one_and_the_first_one() {
    let fixture = Fixture::new();
    assert_eq!(fixture.run("exit 3").await.state, TaskState::Error);
    fixture.retry(Some("echo mine > code")).await;

    let last = block("Prompt of run 2", "> echo mine > code");
    let first = block("Prompt of run 1", "> exit 3");
    let expected = with(&format!("- runs: 2\n{last}{first}"));
    assert_eq!(fixture.opened().await, expected);
}

#[tokio::test]
async fn after_a_fix_the_prompt_of_the_person_is_there_and_not_that_of_the_fix() {
    let fixture = Fixture::with_gate("grep good code");
    let task = fixture.run("echo bad > code").await;
    assert_eq!(task.state, TaskState::Failed);
    let plan = fixture.scheduler.plan_fix(project(), id(1)).await.unwrap();
    let script = "echo good > code".to_owned();
    let fix = fixture
        .scheduler
        .fix(project(), id(1), plan.faults(), script, None);
    fix.await.unwrap();
    let task = fixture.scheduler.wait(&project(), id(1)).await.unwrap();
    assert_eq!(task.state, TaskState::Passed, "{}", task.reason);

    let says = "- runs: 2, with a prompt that Nook wrote to fix something in run 2\n";
    let prompt = block("Prompt of run 1", "echo bad > code");
    assert_eq!(fixture.opened().await, with(&format!("{says}{prompt}")));
}

/// A task from the issue `true`, with a script after its text that fails.
async fn failed_from_an_issue() -> Fixture {
    let fixture = Fixture::new();
    let issue = Issue {
        number: 52,
        url: "https://github.com/yournook/app/issues/52".to_owned(),
        title: "true".to_owned(),
        body: String::new(),
    };
    let new = NewTask {
        branch: None,
        agent: None,
        scope: Vec::new(),
        work: Work::Prompt("true\nexit 3".to_owned()),
        issue: Some(issue),
        title: None,
    };
    let requested = fixture.scheduler.request_new(project(), new);
    assert_eq!(requested.await.unwrap().id, id(1));
    let task = fixture.scheduler.wait(&project(), id(1)).await.unwrap();
    assert_eq!(task.state, TaskState::Error);
    fixture
}

#[tokio::test]
async fn the_agent_of_a_retry_gets_the_issue_and_every_text_that_was_added() {
    let fixture = failed_from_an_issue().await;
    for script in [Some("exit 4"), None] {
        let script = script.map(str::to_owned);
        let retried = fixture.scheduler.retry(project(), id(1), script, None);
        retried.await.unwrap();
        let task = fixture.scheduler.wait(&project(), id(1)).await.unwrap();
        assert_eq!(task.state, TaskState::Error);
    }
    fixture.retry(Some("echo mine > code")).await;

    let runs = fixture.details().await.agent_runs;
    let got: Vec<&str> = runs
        .iter()
        .map(|run| {
            let got = run.agent_prompt.as_deref().unwrap();
            got.strip_suffix(FORM).unwrap().trim_end()
        })
        .collect();
    let before = "The user runs this task again and adds to what they asked for. The oldest part \
                  is first, and what they ask for now is at the end. If two parts disagree, the \
                  later one counts.\n\n\
                  ## What the user asked for\n\ntrue\nexit 3\n\n";
    let second = format!("{before}## What the user asks for now\n\nexit 4");
    let last = format!(
        "{before}## What the user asked for after that\n\nexit 4\n\n\
         ## What the user asks for now\n\necho mine > code"
    );
    // Without a text, the agent gets the same as the first one.
    assert_eq!(got, ["true\nexit 3", &second, "true\nexit 3", &last]);
    // What the user wrote for each run is still known apart from that.
    let wrote: Vec<_> = runs
        .iter()
        .filter_map(|run| run.prompt.as_deref())
        .collect();
    assert_eq!(
        wrote,
        ["true\nexit 3", "exit 4", "true\nexit 3", "echo mine > code"]
    );
}

#[tokio::test]
async fn a_task_from_an_issue_closes_it_and_has_what_was_added_to_it() {
    let fixture = failed_from_an_issue().await;
    fixture.retry(Some("true\necho mine > code")).await;

    let last = block("Prompt of run 2", "echo mine > code");
    let checked = with(&format!("- runs: 2\n{last}"));
    let expected = format!("Closes #52.\n\nexit 3\n\n{checked}");
    assert_eq!(fixture.opened().await, expected);
}
