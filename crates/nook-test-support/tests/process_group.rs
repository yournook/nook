mod common;

use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Duration;

use common::KillOnDrop;
use nook_test_support::{
    FakeAgent, Step, TempHome, TestRepo, isolate_git, kill_process_group, live_processes_in_group,
    wait_until,
};

const LONG: Duration = Duration::from_secs(30);

#[test]
fn reports_a_live_background_child_and_none_after_the_group_is_killed() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let script = FakeAgent::new()
        .step(Step::Background(vec![Step::WaitForFile(
            home.path().join("gate"),
        )]))
        .write_to(&home.path().join("agent"));

    let mut leader = Command::new(script.path());
    isolate_git(&mut leader)
        .current_dir(repo.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    let mut leader = leader.spawn().unwrap();
    let group = KillOnDrop(leader.id());
    assert!(leader.wait().unwrap().success());
    let child = wait_until(LONG, || {
        script.children().first().copied().ok_or("no child")
    });

    let alive = live_processes_in_group(group.0);
    assert!(alive.contains(&child), "{alive:?} should contain {child}");
    assert!(
        !alive.contains(&group.0),
        "the leader has exited: {alive:?}"
    );

    kill_process_group(group.0);

    wait_until(LONG, || {
        let alive = live_processes_in_group(group.0);
        if alive.is_empty() { Ok(()) } else { Err(alive) }
    });
}

#[test]
fn a_group_whose_processes_have_all_exited_is_empty() {
    let mut command = Command::new("true");
    command.process_group(0);
    let mut child = command.spawn().unwrap();
    let group = child.id();
    child.wait().unwrap();

    wait_until(LONG, || {
        let alive = live_processes_in_group(group);
        if alive.is_empty() { Ok(()) } else { Err(alive) }
    });
}

#[test]
fn a_zombie_is_not_reported_as_alive() {
    let mut command = Command::new("true");
    command.process_group(0);
    let mut child = command.spawn().unwrap();
    let group = child.id();
    // The child is not waited for yet: once it has exited it is a zombie.
    wait_until(LONG, || {
        let output = Command::new("ps")
            .args(["-p", &group.to_string(), "-o", "stat="])
            .output()
            .unwrap();
        let state = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if state.starts_with('Z') {
            Ok(())
        } else {
            Err(state)
        }
    });

    assert_eq!(live_processes_in_group(group), Vec::<u32>::new());
    child.wait().unwrap();
}

#[test]
fn killing_a_group_that_is_already_gone_does_nothing() {
    let mut command = Command::new("true");
    command.process_group(0);
    let mut child = command.spawn().unwrap();
    let group = child.id();
    child.wait().unwrap();

    kill_process_group(group);
}
