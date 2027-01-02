use std::fs::{self, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::pin::pin;
use std::process::Stdio;
use std::sync::Arc;
use std::task::{Context, Waker};
use std::time::Duration;

use nook_test_support::{TempHome, TestRepo, run_until_stopped, wait_until};
use rustix::fs::OFlags;
use tokio::process::Command;
use tokio::spawn;
use tokio::task::spawn_blocking;
use tokio::time::{advance, pause, resume, timeout};

use super::Engine;
use crate::records::task::TaskId;
use crate::repository::project::ProjectName;
use crate::service::peer::Peer;
use crate::service::protocol::{Reply, Request, Response};
use crate::service::scheduler::Scheduler;
use crate::system::launch::Output;
use crate::system::paths::NookDir;
use crate::system::supervisor::Role;

const LONG: Duration = Duration::from_secs(30);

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
async fn the_mistake_in_the_own_settings_is_told() {
    let home = TempHome::new();
    let engine = engine_of(&home);
    let check = async || match engine.handle(Request::CheckSettings, Peer::own()).await {
        Reply::One(Response::SettingsChecked { mistake }) => mistake,
        reply => panic!("{reply:?}"),
    };
    assert_eq!(check().await, None, "there is no file");

    let file = NookDir::new(home.nook_dir()).config_file();
    let text = "[pull_request]\nauto_merge = true\n";
    fs::create_dir_all(home.nook_dir()).unwrap();
    fs::write(&file, text).unwrap();
    assert_eq!(check().await, None);

    fs::write(&file, format!("{text}mergemethod = 1\n")).unwrap();
    let mistake = check().await.unwrap();
    assert!(mistake.contains("mergemethod"), "{mistake}");
}

#[tokio::test]
async fn who_watches_the_usage_learns_which_agents_cannot_tell_theirs() {
    let home = TempHome::new();
    add_project_with_opencode(&home);
    let engine = engine_of(&home);

    let reply = engine.handle(Request::WatchUsage, Peer::own()).await;

    let Reply::Usage(mut watcher) = reply else {
        panic!("{reply:?}");
    };
    // On a busy machine, the look can take longer than the client waits.
    let hears = async {
        loop {
            let (_, accounts) = watcher.next().await;
            if !accounts.without_usage.is_empty() {
                return accounts.without_usage;
            }
        }
    };
    let without_usage = timeout(LONG, hears).await.unwrap();
    assert_eq!(without_usage, ["opencode".parse().unwrap()]);
}

fn add_project_with_opencode(home: &TempHome) {
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write_nook_toml(
        "[[agent]]\nname = \"a\"\nkind = \"opencode\"\ncommand = \"opencode\"\n\
         args = [\"{prompt}\"]\n[[gate]]\nname = \"test\"\ncommand = \"true\"\n",
    );
    repo.commit("initial commit");
    home.register_project("app", repo.path());
}

fn engine_of(home: &TempHome) -> Engine {
    let environment = std::iter::empty::<(&str, &str)>().collect();
    let nook = NookDir::new(home.nook_dir());
    Engine::new(Scheduler::new(nook, Arc::default(), environment))
}

#[tokio::test]
async fn settings_that_cannot_be_read_for_long_keep_the_usage_from_nobody() {
    let home = TempHome::new();
    add_project_with_opencode(&home);
    let engine = Arc::new(engine_of(&home));
    let settings = NookDir::new(home.nook_dir()).config_file();
    let mut mkfifo = std::process::Command::new("mkfifo");
    let made = crate::system::spawn::output(mkfifo.arg(&settings)).unwrap();
    assert!(made.status.success());
    let asks = Arc::clone(&engine);
    let asked = spawn(async move {
        tokio::join!(
            asks.handle(Request::WatchUsage, Peer::own()),
            asks.handle(Request::ListAccounts, Peer::own()),
        )
    });
    let pipe = settings.clone();
    let hangs = spawn_blocking(move || {
        wait_until(LONG, || {
            // Without a reader, this fails instead of waiting for one.
            let nonblocking = OFlags::NONBLOCK.bits().cast_signed();
            let mut options = OpenOptions::new();
            options.write(true).custom_flags(nonblocking).open(&pipe)
        })
    });
    let pipe = hangs.await.unwrap();

    pause();
    advance(Duration::from_secs(2)).await;
    resume();
    let reply = timeout(LONG, asked).await;

    fs::remove_file(&settings).unwrap();
    drop(pipe);
    let (Reply::Usage(mut watcher), Reply::One(Response::Accounts(known))) =
        reply.unwrap().unwrap()
    else {
        panic!("it is no answer to that");
    };
    assert_eq!(known.without_usage, []);
    let hears = async { while watcher.next().await.1.without_usage.is_empty() {} };
    timeout(LONG, hears).await.unwrap();
}

#[tokio::test]
async fn a_project_that_comes_later_counts_without_anybody_asking() {
    let home = TempHome::new();
    let engine = engine_of(&home);
    let scheduler = engine.scheduler.clone();
    let mut accounts = scheduler.accounts().watch();
    let comes = async {
        add_project_with_opencode(&home);
        engine.handle(Request::RefreshProjects, Peer::own()).await;
        let counts = accounts.wait_for(|list| !list.without_usage.is_empty());
        timeout(LONG, counts).await.unwrap().unwrap();
    };
    tokio::select! {
        // It is to follow the projects before one comes.
        biased;
        () = scheduler.clone().look_again_when_projects_change() => panic!("it ended"),
        () = comes => {}
    }
}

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
        run: None,
    };
    let show = Request::ShowTask {
        project,
        task,
        only_recorded: false,
    };
    let engine = Engine::idle();
    let supervisor = engine.scheduler.supervisor();
    let mut command = Command::new("sh");
    command.args(["-c", &format!("exec {}", run_until_stopped())]);
    let output = Output::To([Stdio::null(), Stdio::null()]);
    let (spawned, _waits) = supervisor
        .launch(&command, output, Some(Role::Task))
        .unwrap();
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
