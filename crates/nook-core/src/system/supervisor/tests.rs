use std::collections::{HashSet, VecDeque};
use std::io;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nook_test_support::{
    TempHome, kill_process_group, live_processes_in_group, run_until_stopped, wait_until,
    wait_until_exists,
};
use rustix::io::Errno;
use rustix::process::Pid;
use tokio::process::Command;

use super::{
    GRACE, KILL_DEADLINE, Known, LIST_INTERVAL, LONGEST_LIST, LONGEST_SESSION_STOP, LONGEST_STOP,
    Output, POLL_INTERVAL, ProcessGroup, State, Supervisor, kill_sessions_within, kill_within,
    may_run, parent_in, parents, process_ids, terminate, unless_ended,
};
use crate::system::supervisor::Role;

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

/// A list of the processes without one that runs would be taken for its end.
#[test]
fn a_process_of_linux_that_cannot_be_read_for_a_moment_does_not_count_as_ended() {
    let failed = |error: Errno| unless_ended(Err(error.into()));
    for error in [Errno::NOENT, Errno::SRCH, Errno::ACCESS, Errno::PERM] {
        assert_eq!(failed(error).unwrap(), None, "{error}");
    }
    for error in [Errno::MFILE, Errno::NOMEM, Errno::IO] {
        assert_eq!(
            failed(error).unwrap_err().raw_os_error(),
            Some(error.raw_os_error())
        );
    }
    assert_eq!(
        unless_ended(Ok(b"12".to_vec())).unwrap(),
        Some(b"12".to_vec())
    );
}

#[tokio::test]
async fn an_agent_is_known_from_its_start_until_it_is_stopped() {
    let supervisor = Supervisor::new();
    // They are known also while they wait.
    let step = |agent| {
        let output = Output::To([Stdio::null(), Stdio::null()]);
        let launched = supervisor.launch(&endless_command(), output, agent);
        let (spawned, waits) = launched.unwrap();
        (KillGroup(spawned.pgid), waits)
    };
    let roles = [Role::Task, Role::Lead { asks: true }];
    let ((first, _waits), (second, _too)) = (step(Some(roles[0])), step(Some(roles[1])));
    let _check = step(None);
    let ids = [&first, &second].map(|group| i32::try_from(group.0).unwrap());
    let agents = [(ids[0], roles[0]), (ids[1], roles[1])];

    assert_eq!(supervisor.agents(), agents);
    supervisor.stop(first.0).await.unwrap();
    assert_eq!(supervisor.agents(), agents[1..]);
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

#[test]
fn a_group_may_run_until_its_last_process_has_exited_also_if_nobody_reaps_it() {
    let start = |command: &str| {
        let mut shell = std::process::Command::new("/bin/sh");
        shell.args(["-c", command]);
        std::os::unix::process::CommandExt::process_group(&mut shell, 0);
        crate::system::spawn::spawn_blocking(&mut shell).unwrap()
    };
    let mut runs = start(&format!("exec {}", run_until_stopped()));
    let _cleanup = KillGroup(runs.id());
    let mut exits = start("exit 0");
    let is_over = || (!may_run(exits.id())).then_some(()).ok_or("it may run");
    wait_until(LONG, is_over);
    assert!(may_run(runs.id()));
    exits.wait().unwrap();

    kill_process_group(runs.id());
    runs.wait().unwrap();
    assert!(!may_run(runs.id()));
    // This one stands for no group.
    assert!(!may_run(0));
}

#[tokio::test]
async fn the_shutdown_stops_no_process_before_the_end_of_what_is_not_cut_off() {
    let supervisor = Supervisor::new();
    let group = supervisor.spawn(endless_command(), None).unwrap();
    let _cleanup = KillGroup(group.pgid);
    let step = supervisor.not_cut_off().await;
    let recorded = std::cell::Cell::new(false);
    let first = async { recorded.set(true) };
    let mut shutdown = Box::pin(supervisor.shutdown_after(first));

    for _ in 0..2 {
        assert!(poll_now(shutdown.as_mut()).await.is_none());
        // The end of a gate counts as ended by the shutdown, also if this daemon is killed now.
        assert!(supervisor.is_stopping() && recorded.get());
        supervisor.spawn(endless_command(), None).unwrap_err();
        // The step starts further processes.
        let mut git = std::process::Command::new("true");
        let mut git = supervisor.joining().start(group.pgid, &mut git).unwrap();
        assert!(git.wait().unwrap().success());
    }

    drop(step);
    shutdown.await.unwrap();
    assert_eq!(live_processes_in_group(group.pgid), Vec::<u32>::new());
}

/// What `future` returns if it is ready now.
async fn poll_now<T>(mut future: std::pin::Pin<&mut impl Future<Output = T>>) -> Option<T> {
    std::future::poll_fn(|context| match future.as_mut().poll(context) {
        std::task::Poll::Ready(value) => std::task::Poll::Ready(Some(value)),
        std::task::Poll::Pending => std::task::Poll::Ready(None),
    })
    .await
}

#[tokio::test]
async fn a_process_that_nobody_reaps_does_not_hold_up_what_is_left_to_the_shutdown() {
    let supervisor = Supervisor::new();
    supervisor.shutdown().await.unwrap();
    let mut command = std::process::Command::new("true");
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut exited = crate::system::spawn::spawn_blocking(&mut command).unwrap();

    let own = [exited.id()];
    let wait = supervisor.left_to_shutdown(&own);
    let waited = tokio::time::timeout(Duration::from_secs(30), wait).await;

    assert!(!ProcessGroup::orphan(exited.id()).unwrap().is_gone());
    exited.wait().unwrap();
    waited.expect("it does nothing anymore");
}

/// The group of the job that wrote its ID to `ready` in `home`.
fn job_in(home: &TempHome) -> KillGroup {
    let started = wait_until(LONG, || {
        std::fs::read_to_string(home.path().join("ready")).map_err(|error| error.to_string())
    });
    KillGroup(started.trim().parse().unwrap())
}

/// Starts what runs the shell script `job` in a group of its own, in a session whose leader has
/// ended. Returns the ID of that session, and the group once the script has written it to `ready`.
fn job_of_a_session(home: &TempHome, job: &str) -> (u32, KillGroup) {
    let script = "use POSIX; setsid() > 0 or die; if (!fork) { setpgid(0, 0); exec 'sh', '-c', \
                  $ARGV[0] }";
    let mut leader = std::process::Command::new("perl");
    leader.args(["-e", script, job]).current_dir(home.path());
    let mut leader = crate::system::spawn::spawn_blocking(&mut leader).unwrap();
    let id = leader.id();
    assert!(leader.wait().unwrap().success());
    let job = job_in(home);
    assert!(ProcessGroup::orphan(id).unwrap().is_gone());
    (id, job)
}

/// An interactive agent leads a session, and its shell can put a job in a group of its own.
#[tokio::test]
async fn a_job_of_a_session_whose_leader_has_ended_is_waited_for_in_a_shutdown() {
    let home = TempHome::new();
    let over = home.path().join("over");
    let job = format!(
        "echo $$ > new; mv new ready; {}",
        wait_until_exists(&format!("'{}'", over.display()))
    );
    let (id, _job) = job_of_a_session(&home, &job);

    let supervisor = Supervisor::new();
    // Without a shutdown, there is nothing to wait for.
    supervisor.left_to_shutdown(&[id]).await;
    supervisor.shutdown().await.unwrap();
    // No process has an ID as high as this.
    let ids = [i32::MAX.unsigned_abs(), id];
    let mut wait = std::pin::pin!(supervisor.left_to_shutdown(&ids));
    // It looks at the processes before it waits, so one that finds none ends by then.
    let early = tokio::time::timeout(Duration::from_millis(300), wait.as_mut()).await;
    early.expect_err("the job still runs");
    std::fs::write(&over, "").unwrap();
    let late = tokio::time::timeout(LONG, wait).await;
    late.expect("the job has ended");
}

/// Everything of the user can get SIGTERM at once, for example at a logout. The agent then ends
/// before the shutdown looks at its group, and nobody but the shutdown can end what it leaves.
#[tokio::test]
async fn a_job_of_an_agent_that_ends_while_the_shutdown_begins_is_killed() {
    let home = TempHome::new();
    let leave = home.path().join("leave");
    let job = format!(
        "trap '' TERM HUP; echo $$ > new; mv new ready; exec {}",
        run_until_stopped()
    );
    let script = "use POSIX; if (!fork) { setpgid(0, 0); exec 'sh', '-c', $ARGV[0] } \
                  exec 'sh', '-c', $ARGV[1]";
    let mut agent = Command::new("perl");
    let until_told = wait_until_exists(&format!("'{}'", leave.display()));
    agent
        .args(["-e", script, &job, &until_told])
        .current_dir(home.path());
    let (_terminal, pts) = pty_process::open().unwrap();
    let supervisor = Supervisor::new();
    let pgid = supervisor.spawn(agent, Some(pts)).unwrap().pgid;
    let _agent = KillGroup(pgid);
    let job = job_in(&home);
    let agent = ProcessGroup::orphan(pgid).unwrap();

    let first = async {
        std::fs::write(&leave, "").unwrap();
        // Whoever reaps it runs on this thread too.
        while !agent.is_gone() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(live_processes_in_group(job.0), [job.0]);
    };
    supervisor.shutdown_after(first).await.unwrap();

    assert_eq!(live_processes_in_group(job.0), Vec::<u32>::new());
    let own = [pgid];
    let wait = tokio::time::timeout(LONG, supervisor.left_to_shutdown(&own)).await;
    wait.expect("nothing of the agent is left");
}

/// Its ID can be that of a session of the user by now, which has nothing to do with Nook.
#[tokio::test]
async fn a_shutdown_kills_no_session_for_a_group_that_was_stopped_before_or_led_none() {
    for (is_over, may_lead_session) in [(true, true), (false, false)] {
        let home = TempHome::new();
        let job = format!("echo $$ > new; mv new ready; exec {}", run_until_stopped());
        let (id, job) = job_of_a_session(&home, &job);
        let supervisor = Supervisor::new();
        let group = ProcessGroup {
            may_lead_session,
            ..ProcessGroup::orphan(id).unwrap()
        };
        *supervisor.lock() = State::Accepting(vec![Known { group, is_over }]);

        supervisor.shutdown().await.unwrap();

        assert_eq!(live_processes_in_group(job.0), [job.0], "{is_over}");
    }
}

/// The runtime of the daemon has one thread, as that of this test.
#[tokio::test]
async fn a_shutdown_goes_on_while_the_list_of_the_processes_hangs() {
    let supervisor = Supervisor::new();
    let pgid = supervisor.spawn(endless_command(), None).unwrap().pgid;
    let _cleanup = KillGroup(pgid);
    let (hangs, hung) = tokio::sync::oneshot::channel();
    let (goes_on, waits) = std::sync::mpsc::channel();
    let once = Arc::new(Mutex::new(Some((hangs, waits))));
    let list = move || {
        // Only the first one hangs.
        let Some((hangs, waits)) = once.lock().unwrap().take() else {
            return Ok(HashSet::new());
        };
        hangs.send(()).unwrap();
        let waited = waits.recv_timeout(LONG);
        waited.map(|()| HashSet::new()).map_err(io::Error::other)
    };
    let own = [pgid];
    let begun = async {
        while !supervisor.is_stopping() {
            tokio::task::yield_now().await;
        }
    };
    let wait = async {
        begun.await;
        let waits = || supervisor.left_to_shutdown_in(&own, list.clone());
        tokio::join!(waits(), waits());
    };
    let mut wait = std::pin::pin!(wait);
    let first = async { hung.await.expect("somebody lists the processes") };
    let shutdown = supervisor.shutdown_after(first);

    tokio::select! {
        biased;
        () = wait.as_mut() => panic!("nobody knows yet whether something still runs"),
        stopped = shutdown => stopped.unwrap(),
    }

    assert_eq!(live_processes_in_group(pgid), Vec::<u32>::new());
    goes_on.send(()).expect("the list still hangs");
    let waited = tokio::time::timeout(LONG, wait).await;
    waited.expect("nothing runs by the list");
}

/// The time passes here, because it stands still while another thread is waited for.
#[tokio::test]
async fn a_list_that_hangs_holds_up_the_end_of_a_session_only_until_the_limit() {
    // Nobody knows whether what an earlier list had is still there.
    for finds_first in [false, true] {
        let (ends, waits) = std::sync::mpsc::channel::<()>();
        let found = finds_first.then(|| ProcessGroup::orphan(i32::MAX.unsigned_abs()).unwrap());
        let state = Arc::new(Mutex::new((found, waits)));
        let hangs = move |_: &[Pid]| {
            let (found, waits) = &mut *state.lock().unwrap();
            if let Some(found) = found.take() {
                return Ok(vec![found]);
            }
            let _ = waits.recv_timeout(LONG);
            Ok(Vec::new())
        };
        let start = Instant::now();

        let longest_list = Duration::from_millis(500);
        let sessions = vec![Pid::from_raw(i32::MAX).unwrap()];
        // Only the limit of a list ends this in time.
        let killed = kill_sessions_within(sessions, LONG, longest_list, hangs).await;

        let error = killed.unwrap_err().to_string();
        assert_eq!(error, "could not list the processes in time");
        assert!(start.elapsed() < LONG / 2);
        drop(ends);
    }
}

/// The time only passes while the wait sleeps.
#[tokio::test(start_paused = true)]
async fn a_list_that_fails_is_made_again_until_the_limit() {
    let fails = || Err("too many open files");
    let gone = || Ok(Vec::new());
    // A signal reaches nothing there, because no process has an ID as high as this.
    let runs = || Ok(vec![ProcessGroup::orphan(i32::MAX.unsigned_abs()).unwrap()]);
    let (short, long) = (POLL_INTERVAL, LIST_INTERVAL);
    let failed = "could not list the processes: too many open files";
    let survived = "processes are still alive in the process groups 2147483647";
    let limit = 3 * long;
    let until_then = usize::try_from(limit.as_millis() / short.as_millis()).unwrap();
    // One that is made by then finds something, and then come these.
    let at_the_limit = |last: Vec<_>| [vec![runs(); until_then], last].concat();
    // The lists, of which the last one stays, how long that takes, and the error.
    for (lists, time, says) in [
        (vec![gone()], short, None),
        (vec![fails(), gone()], long + short, None),
        // One that was started while the first list was made is only in the next.
        (vec![gone(), runs(), gone()], 3 * short, None),
        (vec![gone(), fails(), gone()], long + 2 * short, None),
        (vec![fails()], limit, Some(failed)),
        (vec![runs()], limit, Some(survived)),
        // The second one without any is made after the limit too.
        (at_the_limit(vec![gone()]), limit + short, None),
        (
            at_the_limit(vec![gone(), runs()]),
            limit + short,
            Some(survived),
        ),
        (
            at_the_limit(vec![gone(), fails()]),
            limit + short,
            Some(failed),
        ),
    ] {
        let lists = Arc::new(Mutex::new(VecDeque::from(lists)));
        let list = move |asked: &[Pid]| {
            assert_eq!(asked, [Pid::from_raw(i32::MAX).unwrap()]);
            let mut lists = lists.lock().unwrap();
            let next = lists.front().unwrap().clone();
            if lists.len() > 1 {
                lists.pop_front();
            }
            next.map_err(io::Error::other)
        };
        let start = tokio::time::Instant::now();

        let sessions = vec![Pid::from_raw(i32::MAX).unwrap()];
        let killed = kill_sessions_within(sessions, limit, LONG, list).await;

        let error = killed
            .err()
            .map(|error| crate::system::error::describe(&error));
        assert_eq!(error.as_deref(), says);
        assert_eq!(start.elapsed(), time, "{says:?}");
    }
}

/// How the end of a session goes with the limits of the daemon if each of its `lists` takes the time
/// that it is given with, and the last one stays. Returns how long that takes too.
///
/// The time stands still while another thread is waited for, so whoever calls this lets it pass.
async fn end_with_slow_lists(
    lists: Vec<(Duration, Result<Vec<ProcessGroup>, &'static str>)>,
) -> (Option<String>, Duration) {
    let (begins, mut begun) = tokio::sync::mpsc::unbounded_channel();
    let lists = Arc::new(Mutex::new(VecDeque::from(lists)));
    let list = move |_: &[Pid]| {
        let (takes, found) = {
            let mut lists = lists.lock().unwrap();
            let next = lists.front().unwrap().clone();
            if lists.len() > 1 {
                lists.pop_front();
            }
            next
        };
        let (ends, waits) = std::sync::mpsc::channel::<()>();
        // Nobody waits for it anymore if the test is over.
        let _ = begins.send((takes, ends));
        let _ = waits.recv_timeout(LONG);
        found.map_err(io::Error::other)
    };
    let start = tokio::time::Instant::now();
    let sessions = vec![Pid::from_raw(i32::MAX).unwrap()];
    let mut kill = std::pin::pin!(kill_sessions_within(
        sessions,
        KILL_DEADLINE,
        LONGEST_LIST,
        list
    ));
    let killed = loop {
        let (takes, ends) = tokio::select! {
            biased;
            killed = kill.as_mut() => break killed,
            list = begun.recv() => list.unwrap(),
        };
        // It is over if that is longer than a list may take.
        tokio::select! {
            biased;
            killed = kill.as_mut() => break killed,
            () = tokio::time::advance(takes) => {}
        }
        let _ = ends.send(());
    };
    let error = killed
        .err()
        .map(|error| crate::system::error::describe(&error));
    (error, start.elapsed())
}

/// As on a computer that is very busy: everything is dead, and only the lists take long.
#[tokio::test(start_paused = true)]
async fn a_list_that_is_only_slow_is_no_reason_for_a_failure() {
    let slow = Duration::from_secs(3);
    let gone = || (slow, Ok(Vec::new()));
    let fails = || (slow, Err("too many open files"));
    // A signal reaches nothing there, because no process has an ID as high as this.
    let group = ProcessGroup::orphan(i32::MAX.unsigned_abs()).unwrap();
    let runs = || (slow, Ok(vec![group.clone()]));
    let failed = "could not list the processes: too many open files";
    let survived = "processes are still alive in the process groups 2147483647";
    // The lists, of which the last one stays, how many are made, and the error.
    for (lists, made, says) in [
        (vec![gone()], 2, None),
        (vec![runs(), gone()], 3, None),
        (vec![runs(), runs(), gone()], 4, None),
        (vec![fails(), fails(), gone()], 4, None),
        (vec![gone(), runs(), gone()], 4, None),
        // These begin after 0 s, 3 s, and 6 s, and the last one says how it is.
        (vec![runs()], 3, Some(survived)),
        (vec![fails()], 3, Some(failed)),
        (vec![runs(), runs(), gone(), runs()], 4, Some(survived)),
    ] {
        let (error, time) = end_with_slow_lists(lists).await;

        assert_eq!(error.as_deref(), says, "{made}");
        assert!(time >= made * slow, "{made}: {time:?}");
        assert!(
            time < made * slow + Duration::from_secs(1),
            "{made}: {time:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn the_end_of_a_session_takes_no_longer_than_whoever_waits_for_it_expects() {
    let second = Duration::from_secs(1);
    let group = ProcessGroup::orphan(i32::MAX.unsigned_abs()).unwrap();
    let runs = |takes| (takes, Ok(vec![group.clone()]));
    let gone = |takes| (takes, Ok(Vec::new()));
    let almost = LONGEST_LIST.checked_sub(Duration::from_millis(1)).unwrap();

    // The second list begins right before the limit of the processes.
    let begins_late = KILL_DEADLINE.checked_sub(2 * POLL_INTERVAL).unwrap();
    let lists = vec![runs(begins_late), runs(almost), gone(almost), gone(almost)];
    let (error, time) = end_with_slow_lists(lists).await;
    assert_eq!(error, None);
    // Only the pauses between the lists can be added.
    assert!(time < LONGEST_SESSION_STOP + second, "{time:?}");
    assert!(time + second > LONGEST_SESSION_STOP, "{time:?}");

    // One that hangs ends it.
    let lists = vec![gone(2 * LONGEST_LIST)];
    let (error, time) = end_with_slow_lists(lists).await;
    let not_in_time = "could not list the processes in time";
    assert_eq!(error.as_deref(), Some(not_in_time));
    assert!(time < 2 * LONGEST_LIST + second, "{time:?}");
}

/// The time only passes while the wait sleeps.
#[tokio::test(start_paused = true)]
async fn a_leader_is_waited_for_while_another_process_is_in_its_group() {
    let start = |group: u32| {
        let mut command = std::process::Command::new("sh");
        command.args(["-c", &format!("exec {}", run_until_stopped())]);
        std::os::unix::process::CommandExt::process_group(&mut command, group.cast_signed());
        crate::system::spawn::spawn_blocking(&mut command).unwrap()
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
    // To stop a group that does not go takes this long. Then its session can take this much longer.
    let mut command = std::process::Command::new("true");
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut stays = crate::system::spawn::spawn_blocking(&mut command).unwrap();
    let begin = tokio::time::Instant::now();
    let stopped = terminate(vec![ProcessGroup::orphan(stays.id()).unwrap()], GRACE).await;
    let longest = begin.elapsed() + LONGEST_SESSION_STOP;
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
    let mut exited = crate::system::spawn::spawn_blocking(&mut command).unwrap();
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
    let nook = crate::system::paths::NookDir::new(home.nook_dir());
    std::fs::create_dir_all(nook.root()).unwrap();
    assert_eq!(
        Supervisor::of_daemon(&nook).unwrap().pipe,
        nook.trace_pipe()
    );
    assert_ne!(Supervisor::new().pipe, nook.trace_pipe());
}
