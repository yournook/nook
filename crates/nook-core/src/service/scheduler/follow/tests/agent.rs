//! Tests of changing the agent of a task that has not started. Those of the agent that
//! `[github.issues]` names are in `crates/nook-cli/tests/issues.rs`.

use super::label::HOLD;
use super::*;
use crate::Error;
use crate::records::queue::Reschedule;

/// An `[[agent]]` that writes its name into the file `ran`, and changes something.
fn agent(name: &str) -> String {
    format!(
        "[[agent]]\nname = \"{name}\"\ncommand = \"/bin/sh\"\n\
         args = [\"-c\", \"echo {name} | tee ran > code\", \"{{prompt}}\"]\n"
    )
}

impl Fixture {
    /// The agent of each run of task `number`.
    async fn agents_of(&self, number: u64) -> Vec<String> {
        let details = self.scheduler.task_details(&project(), id(number)).await;
        let runs = details.unwrap().agent_runs.into_iter();
        runs.map(|run| run.agent).collect()
    }

    async fn set_agent(&self, number: u64, agent: &str) -> Result<Task, Error> {
        let change = Reschedule {
            agent: Some(agent.to_owned()),
            ..Reschedule::default()
        };
        let scheduler = &self.scheduler;
        scheduler.change_task(project(), id(number), change).await
    }
}

#[tokio::test]
async fn only_a_task_that_has_not_started_gets_another_agent_and_only_one_that_there_is() {
    let fixture = Fixture::with_a_full_queue(&agent("mine")).await;
    let refused = fixture.set_agent(1, "mine").await.unwrap_err().to_string();
    let says = "; only a waiting or queued task can be changed";
    assert!(refused.ends_with(says), "{refused}");
    assert_eq!(fixture.agents_of(1).await, ["fake"]);

    let new = NewTask::new(project(), Work::Prompt("true".to_owned()));
    fixture.scheduler.request(new).await.unwrap();
    let refused = fixture.set_agent(2, "nobody").await.unwrap_err();
    let says = "no agent named \"nobody\", only \"fake\", \"mine\", in nook.toml and \
                ~/.nook/nook.toml";
    assert_eq!(refused.to_string(), says);

    // What stays the same is not recorded.
    let events = || fixture.store().events(id(2)).unwrap().len();
    let before = events();
    fixture.set_agent(2, "fake").await.unwrap();
    assert_eq!(events(), before);
    fixture.set_agent(2, "mine").await.unwrap();
    assert_eq!(events(), before + 1);
    assert_eq!(fixture.agents_of(2).await, ["mine"]);
}

#[tokio::test]
async fn a_task_that_waits_to_run_again_gets_the_agent_for_that_run_only() {
    let fixture = Fixture::with_one_slot(&agent("mine"));
    let failed = fixture.run("exit 1").await;
    assert_eq!(failed.state, TaskState::Error, "{}", failed.reason);
    let holds = Work::Prompt(HOLD.to_owned());
    let holds = fixture.scheduler.request(NewTask::new(project(), holds));
    holds.await.unwrap();
    let again = fixture.scheduler.retry(project(), id(1), None, None).await;
    assert_eq!(again.unwrap().state, TaskState::Queued);

    fixture.set_agent(1, "mine").await.unwrap();
    assert_eq!(fixture.agents_of(1).await, ["fake", "mine"]);
    let task = fixture.finish(1).await;
    let ran = fs::read_to_string(task.worktree.join("ran")).unwrap();
    assert_eq!(ran, "mine\n");
}

#[tokio::test]
async fn a_conversation_gets_only_an_agent_that_can_have_it() {
    let silent = "interactive_args = []\n";
    let talks = "interactive_args = [\"{prompt}\"]\n";
    let agents = [
        agent("mine"),
        agent("silent"),
        silent.to_owned(),
        agent("talks"),
        talks.to_owned(),
    ];
    let fixture = Fixture::with_a_full_queue(&agents.concat()).await;
    for prompt in [Some("Hello".to_owned()), None] {
        let new = NewTask {
            after: vec![id(1)],
            ..NewTask::new(project(), Work::Conversation(prompt))
        };
        fixture.scheduler.request(new).await.unwrap();
    }

    for number in [2, 3] {
        let refused = fixture.set_agent(number, "mine").await.unwrap_err();
        let says = "the agent \"mine\" cannot run interactively";
        assert!(refused.to_string().starts_with(says), "{refused}");
        assert_eq!(fixture.agents_of(number).await, ["fake"]);
    }
    let refused = fixture.set_agent(2, "silent").await.unwrap_err();
    let says = "the agent \"silent\" does not get a prompt when it runs interactively";
    assert!(refused.to_string().starts_with(says), "{refused}");
    // Without a prompt, there is nothing that it would miss.
    fixture.set_agent(3, "silent").await.unwrap();
    assert_eq!(fixture.agents_of(3).await, ["silent"]);
    fixture.set_agent(2, "talks").await.unwrap();
    assert_eq!(fixture.agents_of(2).await, ["talks"]);
}
