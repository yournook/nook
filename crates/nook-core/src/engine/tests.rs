use std::pin::pin;
use std::process::Stdio;
use std::task::{Context, Waker};

use nook_test_support::run_until_stopped;
use tokio::process::Command;

use super::Engine;
use crate::launch::Output;
use crate::peer::Peer;
use crate::project::ProjectName;
use crate::protocol::{Reply, Request, Response};
use crate::task::TaskId;

#[test]
fn everything_is_answered_once_no_request_is_left() {
    let engine = Engine::idle();
    let mut all_answered = pin!(engine.all_answered());
    let mut context = Context::from_waker(Waker::noop());
    let (one, other) = (engine.begin_answer(), engine.begin_answer());

    assert!(all_answered.as_mut().poll(&mut context).is_pending());
    drop(one);
    assert!(all_answered.as_mut().poll(&mut context).is_pending());
    drop(other);
    assert!(all_answered.as_mut().poll(&mut context).is_ready());
}

#[tokio::test]
async fn ping_returns_pong_without_a_socket() {
    let reply = Engine::idle().handle(Request::Ping, Peer::own()).await;
    assert!(matches!(reply, Reply::One(Response::Pong)), "{reply:?}");
}

/// Whether `engine` refuses `request` from `peer` because an agent asks.
async fn refuses(engine: &Engine, request: &Request, peer: Peer) -> bool {
    match engine.handle(request.clone(), peer).await {
        // There is no project, so what is not refused fails for another reason.
        Reply::One(Response::Error { message, .. }) => message.contains("a person has to"),
        other => panic!("expected an error, got {other:?}"),
    }
}

/// Protects `docs/security-model.md#what-nook-protects`,
/// "An agent cannot decide about tasks by mistake."
#[tokio::test]
async fn an_agent_may_only_read_while_it_runs_and_a_person_may_do_everything() {
    let project: ProjectName = "app".parse().unwrap();
    let task = TaskId::new(1).unwrap();
    let stop = Request::StopTask {
        project: project.clone(),
        task,
    };
    let show = Request::ShowTask { project, task };
    let engine = Engine::idle();
    let supervisor = engine.scheduler.supervisor();
    let mut command = Command::new("sh");
    command.args(["-c", &format!("exec {}", run_until_stopped())]);
    let output = Output::To([Stdio::null(), Stdio::null()]);
    let (spawned, _waits) = supervisor.launch(&command, output, true).unwrap();
    let id = spawned.pgid;
    let agent = Peer::with_id(id);

    let while_it_runs = [
        refuses(&engine, &stop, agent).await,
        refuses(&engine, &show, agent).await,
        refuses(&engine, &stop, Peer::own()).await,
    ];
    supervisor.stop(id).await.unwrap();

    assert_eq!(while_it_runs, [true, false, false]);
    assert!(!refuses(&engine, &stop, agent).await);
}
