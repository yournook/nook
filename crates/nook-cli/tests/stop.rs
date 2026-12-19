//! Tests of `nook daemon stop`.

mod common;

use std::process::Output;
use std::time::Duration;

use common::{LONG, StopDaemon, is_alive, pid_in_lock};
use nook_core::event::Event;
use nook_core::paths::NookDir;
use nook_core::project::{ProjectName, register};
use nook_core::store::EventStore;
use nook_core::task::{TaskId, TaskState};
use nook_test_support::{FakeAgent, Step, TempHome, TestRepo, live_processes_in_group, wait_until};

fn daemon(home: &TempHome, action: &str) -> Output {
    home.command(env!("CARGO_BIN_EXE_nook"))
        .args(["daemon", action])
        .output()
        .expect("nook should run")
}

fn assert_prints(output: &Output, expected: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
}

#[test]
fn it_stops_the_daemon_and_the_agent_and_the_next_command_starts_a_new_daemon() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);
    let agent = FakeAgent::new()
        .step(Step::Background(vec![Step::Sleep(Duration::from_secs(
            600,
        ))]))
        .write("ready", "")
        .step(Step::Sleep(Duration::from_secs(600)))
        .write_to(home.path());
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write_nook_toml(&format!(
        "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n[[gate]]\nname = \"test\"\ncommand = \"true\"\n",
        agent.path().display()
    ));
    repo.commit("initial commit");
    let nook = NookDir::new(home.nook_dir());
    let project: ProjectName = "app".parse().expect("the name is valid");
    register(&nook, project.clone(), repo.path()).expect("the project should be registered");
    let run = home
        .command(env!("CARGO_BIN_EXE_nook"))
        .args(["run", "a prompt"])
        .current_dir(repo.path())
        .output()
        .expect("nook should run");
    assert!(run.status.success(), "{run:?}");
    let ready = home.nook_dir().join("worktrees/app/nook-1/ready");
    wait_until(LONG, || {
        ready.exists().then_some(()).ok_or("no agent runs yet")
    });
    let old = pid_in_lock(&home).expect("a daemon should run");
    let store = EventStore::open(&nook, &project).expect("the store should open");
    let id = TaskId::new(1).expect("1 is a task ID");
    // The daemon records a process group just after it has started it, so
    // `ready` can exist before the event.
    let groups = wait_until(LONG, || {
        let groups: Vec<u32> = store
            .events(id)
            .expect("the events should be read")
            .into_iter()
            .filter_map(|recorded| match recorded.event {
                Event::ProcessGroupStarted(started) => Some(started.pgid),
                _ => None,
            })
            .collect();
        if groups.is_empty() {
            Err("no process group is recorded yet")
        } else {
            Ok(groups)
        }
    });
    assert_eq!(groups.len(), 1, "only the agent was started");
    assert_ne!(live_processes_in_group(groups[0]), Vec::<u32>::new());

    let output = daemon(&home, "stop");

    assert_prints(&output, "stopped the nook daemon\n");
    assert_eq!(live_processes_in_group(groups[0]), Vec::<u32>::new());
    assert_eq!(
        store.task(id).expect("the task should be read").state,
        TaskState::Error
    );
    // The lock is released an instant before the process is gone.
    wait_until(LONG, || (!is_alive(old)).then_some(()).ok_or("still alive"));

    let status = home
        .command(env!("CARGO_BIN_EXE_nook"))
        .arg("status")
        .current_dir(repo.path())
        .output()
        .expect("nook should run");

    assert!(status.status.success(), "{status:?}");
    let new = pid_in_lock(&home).expect("a new daemon should run");
    assert!(is_alive(new));
    assert_ne!(new, old);
}

#[test]
fn with_no_daemon_it_says_so_and_starts_none() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);

    assert_prints(&daemon(&home, "stop"), "no nook daemon was running\n");
    assert!(!home.nook_dir().exists());

    // The lock file of a daemon that stopped does not count as one either.
    assert!(daemon(&home, "start").status.success());
    assert_prints(&daemon(&home, "stop"), "stopped the nook daemon\n");
    assert_prints(&daemon(&home, "stop"), "no nook daemon was running\n");
    assert!(!home.nook_dir().join("daemon.sock").exists());
}
