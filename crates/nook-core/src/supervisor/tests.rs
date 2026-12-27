use std::io;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nook_test_support::{
    TempHome, kill_process_group, live_processes_in_group, run_until_stopped, wait_until,
    wait_until_exists,
};
use tokio::process::Command;

use super::{
    GRACE, KILL_DEADLINE, LONGEST_STOP, Output, ProcessGroup, Supervisor, kill_within, parent_in,
    parents, process_ids, terminate,
};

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
    // They are known also while they wait.
    let step = |is_agent| {
        let output = Output::To([Stdio::null(), Stdio::null()]);
        let launched = supervisor.launch(&endless_command(), output, is_agent);
        let (spawned, waits) = launched.unwrap();
        (KillGroup(spawned.pgid), waits)
    };
    let ((first, _waits), (second, _too)) = (step(true), step(true));
    let _check = step(false);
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
async fn a_process_joins_only_a_group_of_the_supervisor_that_goes_on() {
    let supervisor = Supervisor::new();
    let start = || {
        KillGroup(
            supervisor
                .spawn(endless_command(), None)
                .expect("it starts")
                .pgid,
        )
    };
    let (stopped, goes_on) = (start(), start());
    let joining = supervisor.joining();
    // It would end by itself, but only the group says whether it was started.
    let join = |pgid| joining.start(pgid, &mut std::process::Command::new("true"));
    for group in [&stopped, &goes_on] {
        assert!(join(group.0).unwrap().wait().unwrap().success());
    }

    supervisor.stop(stopped.0).await.unwrap();

    // One that no supervisor started is refused too, though it is there.
    let own = rustix::process::getpgrp().as_raw_nonzero().get();
    for pgid in [stopped.0, own.cast_unsigned()] {
        let error = join(pgid).unwrap_err();
        assert_eq!(error.to_string(), "the step that it belongs to is over");
    }
    assert!(join(goes_on.0).unwrap().wait().unwrap().success());
    supervisor.shutdown().await.unwrap();
    join(goes_on.0).unwrap_err();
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

/// An interactive agent leads a session, and its shell can put a job in a group of its own.
#[tokio::test]
async fn a_job_of_a_session_whose_leader_has_ended_is_waited_for_in_a_shutdown() {
    let home = TempHome::new();
    let (ready, over) = (home.path().join("ready"), home.path().join("over"));
    let job = format!(
        "echo $$ > new; mv new ready; {}",
        wait_until_exists(&format!("'{}'", over.display()))
    );
    let script = "use POSIX; setsid() > 0 or die; if (!fork) { setpgid(0, 0); exec 'sh', '-c', \
                  $ARGV[0] }";
    let mut leader = std::process::Command::new("perl");
    leader.args(["-e", script, &job]).current_dir(home.path());
    let mut leader = crate::spawn::spawn_blocking(&mut leader).unwrap();
    let id = leader.id();
    assert!(leader.wait().unwrap().success());
    let started = wait_until(LONG, || {
        std::fs::read_to_string(&ready).map_err(|error| error.to_string())
    });
    let _cleanup = KillGroup(started.trim().parse().unwrap());
    assert!(ProcessGroup::orphan(id).unwrap().is_gone());

    let supervisor = Supervisor::new();
    // Without a shutdown, there is nothing to wait for.
    supervisor.left_to_shutdown(id).await;
    supervisor.shutdown().await.unwrap();
    let mut wait = std::pin::pin!(supervisor.left_to_shutdown(id));
    // It looks at the processes before it waits, so one that finds none ends by then.
    let early = tokio::time::timeout(Duration::from_millis(300), wait.as_mut()).await;
    early.expect_err("the job still runs");
    std::fs::write(&over, "").unwrap();
    let late = tokio::time::timeout(LONG, wait).await;
    late.expect("the job has ended");
}

/// The time only passes while the wait sleeps.
#[tokio::test(start_paused = true)]
async fn a_leader_is_waited_for_while_another_process_is_in_its_group() {
    let start = |group: u32| {
        let mut command = std::process::Command::new("sh");
        command.args(["-c", &format!("exec {}", run_until_stopped())]);
        std::os::unix::process::CommandExt::process_group(&mut command, group.cast_signed());
        crate::spawn::spawn_blocking(&mut command).unwrap()
    };
    let mut leader = start(0);
    let _cleanup = KillGroup(leader.id());
    let group = ProcessGroup::orphan(leader.id()).unwrap();
    let waited = async |is_stopped| {
        let start = tokio::time::Instant::now();
        group.until_leader_is_alone(is_stopped).await;
        start.elapsed()
    };

    assert_eq!(waited(true).await, Duration::ZERO, "nobody else is there");
    let mut other = start(leader.id());
    let without_a_stop = waited(false).await;
    assert!(without_a_stop >= GRACE, "{without_a_stop:?}");
    assert!(without_a_stop < 2 * GRACE, "{without_a_stop:?}");
    let limit = waited(true).await;
    // To stop a group that does not go takes this long. Its session can take as long as SIGKILL again.
    let mut command = std::process::Command::new("true");
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut stays = crate::spawn::spawn_blocking(&mut command).unwrap();
    let begin = tokio::time::Instant::now();
    let stopped = terminate(vec![ProcessGroup::orphan(stays.id()).unwrap()], GRACE).await;
    let longest = begin.elapsed() + KILL_DEADLINE;
    stays.wait().unwrap();
    stopped.unwrap_err();
    assert!(longest >= LONGEST_STOP, "{longest:?}");
    let room = Duration::from_secs(3);
    assert!(limit > longest + room, "{limit:?} {longest:?}");
    assert!(limit < 2 * LONGEST_STOP, "{limit:?}");
    other.kill().unwrap();
    other.wait().unwrap();
    assert_eq!(
        waited(true).await,
        Duration::ZERO,
        "the other one has ended"
    );
    leader.kill().unwrap();
    leader.wait().unwrap();
}

/// The runtime of the daemon has one thread, as that of this test.
#[tokio::test]
async fn what_runs_is_listed_without_holding_up_the_daemon() {
    let group = ProcessGroup::orphan(i32::MAX.unsigned_abs()).unwrap();
    let (goes_on, waits) = std::sync::mpsc::channel();
    let waits = Arc::new(Mutex::new(waits));
    let list = move || {
        let waited = waits.lock().unwrap().recv_timeout(Duration::from_secs(10));
        waited.map(|()| Vec::new()).map_err(io::Error::other)
    };

    let wait = group.until_alone_in(list);
    let (alone, ()) = tokio::join!(tokio::time::timeout(Duration::from_secs(5), wait), async {
        goes_on.send(()).unwrap();
    });

    alone.expect("the list only waits for what else the daemon does");
}

/// The time passes here, because it stands still while another thread is waited for.
#[tokio::test]
async fn a_list_that_hangs_is_waited_for_only_until_the_limit() {
    let group = ProcessGroup::orphan(i32::MAX.unsigned_abs()).unwrap();
    let (ends, waits) = std::sync::mpsc::channel::<()>();
    let waits = Arc::new(Mutex::new(waits));
    let hangs = move || {
        let _ = waits.lock().unwrap().recv_timeout(LONG);
        Ok(Vec::new())
    };
    let start = Instant::now();

    group
        .until_alone_within(Duration::from_millis(50), hangs)
        .await;

    assert!(start.elapsed() < LONG / 2);
    drop(ends);
}

/// A process can have left the group since somebody listed it.
#[tokio::test]
async fn only_what_a_group_of_an_earlier_daemon_still_reaches_is_killed_with_it() {
    let supervisor = Supervisor::new();
    let start = || KillGroup(supervisor.spawn(endless_command(), None).unwrap().pgid);
    let (group, other) = (start(), start());
    let orphan = ProcessGroup::orphan(group.0).unwrap();
    // No process has an ID as high as this.
    let gone = i32::MAX.unsigned_abs();

    orphan.kill_groups_of([other.0, gone, group.0].into_iter());

    wait_until(LONG, || {
        let left = live_processes_in_group(group.0);
        left.is_empty().then_some(()).ok_or("it is not killed yet")
    });
    assert_eq!(live_processes_in_group(other.0), [other.0]);
}

/// A process that has exited stays in its group until somebody asks for its end.
#[tokio::test(start_paused = true)]
async fn a_group_that_stays_after_sigkill_is_waited_for_only_until_the_limit() {
    let mut command = std::process::Command::new("true");
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut exited = crate::spawn::spawn_blocking(&mut command).unwrap();
    let start = tokio::time::Instant::now();

    let group = ProcessGroup::orphan(exited.id()).unwrap();
    let killed = kill_within(vec![group], LONG).await;

    exited.wait().unwrap();
    killed.unwrap_err();
    assert_eq!(start.elapsed(), LONG);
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
    let pipe = home.path().join("pipe");
    let (group, _spawned) = ProcessGroup::spawn(command, None, &pipe).unwrap();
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

/// The directory for temporary files of whoever started the daemon can go long before it does.
#[test]
fn the_steps_of_a_daemon_have_their_pipe_in_the_directory_of_nook() {
    let home = nook_test_support::TempHome::new();
    let nook = crate::paths::NookDir::new(home.nook_dir());
    std::fs::create_dir_all(nook.root()).unwrap();
    assert_eq!(
        Supervisor::of_daemon(&nook).unwrap().pipe,
        nook.trace_pipe()
    );
    assert_ne!(Supervisor::new().pipe, nook.trace_pipe());
}
