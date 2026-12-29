use std::path::Path;
use std::sync::mpsc;
use std::thread;

use nook_test_support::{TempHome, TestRepo, run_until_stopped, wait_until};
use rustix::process::test_kill_process;

use super::*;
use crate::git::{Hooks, git};

/// Long enough for any git that does not hang.
const LONG: Duration = Duration::from_secs(60);

fn limit(dir: &Path) -> Limit {
    Limit {
        each: LONG,
        until: Instant::now() + LONG,
        stop: Arc::default(),
        printed: dir.to_owned(),
    }
}

/// A git that starts a shell, which writes its process ID to `dir/pid` and hangs with one that it
/// has started.
fn hangs(dir: &Path) -> crate::git::Git {
    let pid = dir.join("pid");
    let runs = run_until_stopped();
    let script = format!("!{runs} & echo $! > '{}'; wait; :", pid.display());
    let alias = format!("alias.hang={script}");
    crate::git::Git::new(Hooks::Off, None, dir).args(["-c", &alias, "hang"])
}

/// The process that [`hangs`] has started, once it has.
fn started(dir: &Path) -> Pid {
    wait_until(LONG, || {
        let pid = fs::read_to_string(dir.join("pid")).unwrap_or_default();
        let pid = pid.trim().parse().ok().and_then(Pid::from_raw);
        pid.ok_or("it has not started")
    })
}

fn until_gone(pid: Pid) {
    wait_until(LONG, || {
        test_kill_process(pid).err().ok_or("it is still there")
    });
}

#[test]
fn the_time_of_all_is_over_only_where_there_is_a_limit() {
    let home = TempHome::new();
    assert!(!is_over());
    assert_eq!(limited(limit(home.path()), is_over), (false, 0));
    let over = Limit {
        until: Instant::now(),
        ..limit(home.path())
    };
    assert_eq!(limited(over, is_over), (true, 0));
}

/// Real processes, because a limit is about killing them.
#[test]
fn a_git_that_hangs_is_killed_with_what_it_has_started() {
    let home = TempHome::new();
    let dir = home.path();
    // Long enough that the shell has written the file: the end is only looked at after that.
    let hung = Limit {
        each: Duration::from_secs(3),
        ..limit(dir)
    };
    let (failed, count) = limited(hung, || hangs(dir).run());
    let failed = failed.unwrap_err().to_string();
    assert!(failed.ends_with("it took too long"), "{failed}");
    assert_eq!(count, 1);
    until_gone(started(dir));
}

#[test]
fn the_git_that_runs_is_killed_once_nook_stops_and_no_other_one_starts() {
    let home = TempHome::new();
    let dir = home.path();
    let limit = limit(dir);
    let stop = limit.stop.clone();
    let (failed, _) = thread::scope(|threads| {
        threads.spawn(|| {
            started(dir);
            assert!(!stop.is_stopped());
            stop.stop();
        });
        limited(limit, || {
            let first = hangs(dir).run().unwrap_err().to_string();
            [first, git(dir, ["version"]).run().unwrap_err().to_string()]
        })
    });
    for failed in failed {
        assert!(failed.ends_with("Nook stops"), "{failed}");
    }
    until_gone(started(dir));
}

/// The daemon ends right after it has stopped them, so nobody else would kill it.
#[test]
fn a_git_is_killed_before_the_stop_returns_and_is_forgotten_once_it_has_ended() {
    let home = TempHome::new();
    let stop = Stop::default();
    let mut hangs = Command::new("/bin/sh");
    hangs.args(["-c", &format!("exec {}", run_until_stopped())]);
    let (mut child, group) = stop.start(&mut hangs).unwrap();
    assert_eq!(stop.status(&mut child, group).unwrap(), None);
    assert_eq!(stop.running().groups, [group]);
    stop.stop();
    // Nothing else kills it, and this waits for its end.
    assert!(!child.wait().unwrap().success());

    let stop = Stop::default();
    let mut ends = Command::new("true");
    let (mut child, group) = stop.start(ends.current_dir(home.path())).unwrap();
    wait_until(LONG, || {
        let status = stop.status(&mut child, group).unwrap();
        status.ok_or("it still runs")
    });
    // Another process can have its ID now.
    assert_eq!(stop.running().groups, []);
}

#[test]
fn no_git_starts_after_the_end_of_all() {
    let home = TempHome::new();
    let over = Limit {
        until: Instant::now(),
        ..limit(home.path())
    };
    let (failed, _) = limited(over, || git(home.path(), ["version"]).run());
    let failed = failed.unwrap_err().to_string();
    assert!(failed.ends_with("it took too long"), "{failed}");
}

/// Git has to be the same with a limit and without one.
#[test]
fn a_git_with_a_limit_says_what_it_says_without_one() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("list", "a\nb\n").commit("a commit");
    let say = || {
        let head = git(repo.path(), ["rev-parse", "HEAD"]).text().unwrap();
        let list = File::open(repo.path().join("list")).unwrap();
        let hash = git(repo.path(), ["hash-object", "--stdin"]).input(list);
        let failed = git(repo.path(), ["merge-base", "HEAD", "nonsense"]).text();
        let failed = failed.unwrap_err().to_string();
        (head, hash.text().unwrap(), failed)
    };
    let without = say();
    let (with, count) = limited(limit(home.path()), say);
    assert_eq!(with, without);
    assert_eq!(count, 3);
}

/// The threads of the daemon do other work after a look.
#[test]
fn a_limit_is_over_with_its_work_also_after_a_panic_and_is_of_one_thread() {
    let home = TempHome::new();
    let work = || {
        assert!(of_next().is_some());
        let (send, other) = mpsc::channel();
        thread::spawn(move || send.send(of_next().is_none()));
        assert!(other.recv().unwrap());
    };
    let ((), count) = limited(limit(home.path()), work);
    assert_eq!(count, 1);
    assert!(of_next().is_none());
    let limit = limit(home.path());
    let panics = move || limited(limit, || panic!("a mistake"));
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(panics)).unwrap_err();
    assert!(of_next().is_none());
}
