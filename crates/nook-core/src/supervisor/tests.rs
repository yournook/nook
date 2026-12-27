use std::time::{Duration, Instant};

use nook_test_support::{
    TempHome, kill_process_group, live_processes_in_group, run_until_stopped, wait_until,
};
use tokio::process::Command;

use super::{ProcessGroup, Supervisor, parent_in, parents, process_ids, terminate};

const LONG: Duration = Duration::from_secs(30);

/// Kills the group when the test ends, even when it panics.
struct KillGroup(u32);

impl Drop for KillGroup {
    fn drop(&mut self) {
        kill_process_group(self.0);
    }
}

fn endless_command() -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", &format!("exec {}", run_until_stopped())]);
    command
}

/// No signal is sent here: with these IDs, it would reach far more than one group.
#[test]
fn a_recorded_id_that_stands_for_more_than_a_group_is_none() {
    for id in [0, 1, u32::MAX] {
        assert!(ProcessGroup::orphan(id).is_none(), "{id}");
    }
    assert_eq!(ProcessGroup::orphan(2).unwrap().id(), 2);
}

#[test]
fn every_process_that_runs_is_listed_with_its_parent() {
    let own = i32::try_from(std::process::id()).unwrap();
    let parent = i32::try_from(std::os::unix::process::parent_id()).unwrap();

    let ids = process_ids().unwrap();
    assert!(ids.contains(&own) && ids.contains(&parent), "{ids:?}");
    let parents = parents().unwrap();
    assert_eq!(parents.get(&own), Some(&parent));
    assert!(parents.contains_key(&parent));
    // `Peer::of` relies on it.
    assert!(!parents.contains_key(&0));
}

#[test]
fn the_parent_is_read_from_the_file_of_linux_whatever_the_name_of_the_process() {
    for (stat, parent) in [
        (&b"12 (sh) S 7 12 12 0 -1"[..], Some(7)),
        (b"12 (a b) R 3) S 7 12 12 0 -1", Some(7)),
        (b"12 (\xff) R 7 12 12 0 -1", Some(7)),
        (b"12 (sh) Z 7 12 12 0 -1", None),
        (b"12 (sh) X 7 12 12 0 -1", None),
        (b"", None),
    ] {
        let text = String::from_utf8_lossy(stat);
        assert_eq!(parent_in(stat), parent, "{text}");
    }
}

#[tokio::test]
async fn an_agent_is_known_from_its_start_until_it_is_stopped() {
    let supervisor = Supervisor::new();
    let agent = || {
        let spawned = supervisor.spawn_agent(endless_command(), None);
        KillGroup(spawned.unwrap().pgid)
    };
    let (first, second) = (agent(), agent());
    let check = supervisor.spawn(endless_command(), None).unwrap();
    let _check = KillGroup(check.pgid);
    let ids = [&first, &second].map(|group| i32::try_from(group.0).unwrap());

    assert_eq!(supervisor.agents(), ids);
    supervisor.stop(first.0).await.unwrap();
    assert_eq!(supervisor.agents(), ids[1..]);
}

#[tokio::test]
async fn spawn_after_shutdown_is_refused() {
    let supervisor = Supervisor::new();
    let pgid = supervisor.spawn(endless_command(), None).unwrap().pgid;
    let _cleanup = KillGroup(pgid);

    supervisor.shutdown().await.unwrap();

    assert_eq!(live_processes_in_group(pgid), Vec::<u32>::new());
    assert_eq!(
        supervisor
            .spawn(endless_command(), None)
            .unwrap_err()
            .to_string(),
        "the daemon is stopping and accepts no new processes"
    );
}

#[tokio::test]
async fn a_process_that_nobody_reaps_does_not_hold_up_what_is_left_to_the_shutdown() {
    let supervisor = Supervisor::new();
    supervisor.shutdown().await.unwrap();
    let mut command = std::process::Command::new("true");
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut exited = crate::spawn::spawn_blocking(&mut command).unwrap();

    let wait = supervisor.left_to_shutdown(exited.id());
    let waited = tokio::time::timeout(Duration::from_secs(30), wait).await;

    assert!(!ProcessGroup::orphan(exited.id()).unwrap().is_gone());
    exited.wait().unwrap();
    waited.expect("it does nothing anymore");
}

/// The computer can shut down and end the processes itself, before the supervisor does.
#[tokio::test]
async fn what_ends_before_the_shutdown_signals_it_was_ended_by_the_shutdown_too() {
    let supervisor = Supervisor::new();
    let pgid = supervisor.spawn(endless_command(), None).unwrap().pgid;
    let _cleanup = KillGroup(pgid);
    assert!(!supervisor.is_stopping());

    let first = async {
        assert!(supervisor.is_stopping());
        assert!(supervisor.spawn(endless_command(), None).is_err());
        assert_eq!(live_processes_in_group(pgid), [pgid]);
    };
    supervisor.shutdown_after(first).await.unwrap();

    assert_eq!(live_processes_in_group(pgid), Vec::<u32>::new());
}

#[tokio::test]
async fn terminate_kills_a_group_that_ignores_sigterm() {
    let home = TempHome::new();
    let ready = home.path().join("ready");
    // The shell and its child both ignore SIGTERM (an ignored signal
    // stays ignored across exec), so only SIGKILL stops them. The file
    // tells the test that the trap is in place.
    let script = format!(r#"trap "" TERM; : > "$1"; {} & wait"#, run_until_stopped());
    let mut command = Command::new("sh");
    command.args(["-c", &script, "sh"]).arg(&ready);
    let (group, _spawned) = ProcessGroup::spawn(command, None).unwrap();
    let pgid = group.id();
    let _cleanup = KillGroup(pgid);
    wait_until(LONG, || {
        ready
            .exists()
            .then_some(())
            .ok_or("the trap is not set yet")
    });
    assert_ne!(live_processes_in_group(pgid), Vec::<u32>::new());

    let start = Instant::now();
    terminate(vec![group], Duration::from_millis(200))
        .await
        .unwrap();

    assert!(start.elapsed() >= Duration::from_millis(200));
    assert_eq!(live_processes_in_group(pgid), Vec::<u32>::new());
}
