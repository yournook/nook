use tokio::runtime::Handle;

use super::start_over;
use crate::config::event::samples::sample_config;
use crate::event::{Event, Retry, StateChanged};
use crate::project::ProjectName;
use crate::scheduler::Scheduler;
use crate::scheduler::retry_stop::Asked;
use crate::scheduler::tests::run_again_while_the_earlier_run_ends;
use crate::store::fixture::{Fixture, created, recorded};
use crate::task::TaskState;
use crate::task::history::History;
use crate::transition::Trigger;

#[test]
fn a_retry_has_a_default_only_for_an_agent_that_can_get_it() {
    let step = |from, trigger| StateChanged::new(from, trigger, "test".to_owned()).unwrap();
    let mut first = created("nook/1");
    (first.prompt, first.interactive) = (Some("first".to_owned()), true);
    let resume = step(TaskState::Error, Trigger::Resume).with_retry(Retry {
        prompt: Some("left".to_owned()),
        agent: "plain".to_owned(),
        interactive: true,
        fix: Vec::new(),
    });
    let events = [
        Event::TaskCreated(first.clone()),
        Event::StateChanged(step(TaskState::Preparing, Trigger::PreparationFailed)),
        Event::StateChanged(resume),
        Event::StateChanged(step(TaskState::Preparing, Trigger::ConversationGone)),
    ];
    let task = Fixture::new().open().create_task(|_| first).unwrap();
    for (count, default) in [(2, "first"), (4, "left")] {
        let history = History::read(recorded(events[..count].to_vec()));
        for (arg, expected) in [("{prompt}", Some(default)), ("chat", None)] {
            let mut agent = sample_config().agents.remove(0);
            agent.interactive_args = Some(vec![arg.to_owned()]);
            let asked = Asked::ended(&task, &history);
            for tells_all in [false, true] {
                let retry = start_over(asked, &agent, None, tells_all).unwrap();
                assert_eq!(retry.prompt.as_deref(), expected, "{arg}");
            }
            let told = start_over(asked, &agent, Some("a"), false);
            assert_eq!(told.is_ok(), expected.is_some(), "{arg}");
        }
    }
}

#[tokio::test]
async fn a_retry_waits_for_a_run_that_has_yet_to_compare_the_refs() {
    let ask = |scheduler: &Scheduler, project: &ProjectName, id| {
        Handle::current().block_on(scheduler.retry(project.clone(), id, None, None))
    };
    run_again_while_the_earlier_run_ends(TaskState::Running, TaskState::Preparing, ask).await;
}
