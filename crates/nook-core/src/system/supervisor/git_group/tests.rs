use std::io::Read as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use nook_test_support::{TempHome, TestRepo, run_until_stopped};
use rustix::process::{Pid, Signal, getpgrp, kill_process};

use super::{Joining, in_group};
use crate::repository::git::git;

/// The process group of a program that git starts.
fn group_of_child(repo: &TestRepo) -> i32 {
    let alias = "alias.group=!ps -o pgid= -p $$";
    let printed = git(repo.path(), ["-c", alias, "group"]).text().unwrap();
    printed.trim().parse().unwrap()
}

#[test]
fn git_is_in_the_group_only_during_the_work_also_after_a_panic() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let own = getpgrp().as_raw_nonzero().get();
    // Any group of this session will do, and there is no other one.
    let id = own.cast_unsigned();

    let worked = in_group((Joining::of(id), id), home.path(), || {
        // One that is read while it runs starts in another way.
        let alias = "alias.group=!ps -o pgid= -p $$";
        let git = git(repo.path(), ["-c", alias, "group"]);
        let mut printed = String::new();
        let mut streamed = git.stream(100, "").unwrap();
        streamed.read_to_string(&mut printed).unwrap();
        [group_of_child(&repo), printed.trim().parse().unwrap()]
    });
    assert_eq!(worked, [own; 2]);
    let left = ["git.stdout", "git.stderr"].map(|name| home.path().join(name).exists());
    assert_eq!(left, [false, false]);

    // A group without a process. Nobody can join it.
    let nobody = 0x3fff_fff0;
    let group = (Joining::of(nobody), nobody);
    let work = || in_group(group, home.path(), || group_of_child(&repo));
    assert!(catch_unwind(AssertUnwindSafe(work)).is_err());
    assert_eq!(group_of_child(&repo), own);
}

#[test]
fn a_process_that_left_the_group_and_keeps_the_output_open_is_not_waited_for() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let runs = run_until_stopped();
    let alias = format!("alias.leave=!{runs} & echo $!; echo said >&2");
    let own = getpgrp().as_raw_nonzero().get().cast_unsigned();

    let (sender, ended) = mpsc::channel();
    // On a thread, because a git that waits for the process never ends.
    thread::spawn(move || {
        let left = in_group((Joining::of(own), own), home.path(), || {
            git(repo.path(), ["-c", &*alias, "leave"]).text().unwrap()
        });
        sender.send(left).unwrap();
    });

    // Long enough for every machine. A test that passes does not wait for it.
    let left = ended.recv_timeout(Duration::from_secs(60)).unwrap();
    let left = left.trim().parse().ok().and_then(Pid::from_raw).unwrap();
    kill_process(left, Signal::KILL).expect("it still ran");
}
