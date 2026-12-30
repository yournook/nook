use std::io::Read as _;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use nook_test_support::{TempHome, TestRepo};
use rustix::process::{Pid, test_kill_process};

use super::SAID;
use crate::repository::git::git;

#[test]
fn a_git_whose_output_nobody_wants_anymore_is_stopped() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    // More than fits into a pipe, so that git cannot end by itself.
    repo.write("a.txt", "x".repeat(1_000_000)).commit("huge");
    let printed = git(repo.path(), ["cat-file", "blob", "HEAD:a.txt"]);
    let mut printed = printed.stream(u64::MAX, "").unwrap();
    printed.read_exact(&mut [0; 10]).unwrap();
    let id = Pid::from_child(&printed.child);
    assert!(test_kill_process(id).is_ok());

    drop(printed);

    // One that has ended, but that nobody has waited for, would still be there.
    assert!(test_kill_process(id).is_err());
}

#[test]
fn only_an_output_over_the_limit_is_cut() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("a.txt", "abcdef").commit("small");
    let read = |limit| {
        let printed = git(repo.path(), ["cat-file", "blob", "HEAD:a.txt"]);
        let mut text = String::new();
        let mut printed = printed.stream(limit, " and more").unwrap();
        assert_eq!(printed.read(&mut []).unwrap(), 0, "it is not the end");
        printed.read_to_string(&mut text).unwrap();
        text
    };

    assert_eq!(read(7), "abcdef");
    assert_eq!(read(6), "abcdef");
    assert_eq!(read(5), "abcde and more");
}

#[test]
fn a_git_with_more_errors_than_fit_into_a_pipe_ends_and_the_last_ones_are_kept() {
    // What git prints, or why it failed, first in pieces and then at once.
    let run = |code: u8| {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let loud = format!(
            "alias.loud=!head -c 1000000 /dev/zero | tr '\\0' e >&2; echo printed; \
             echo last >&2; exit {code}"
        );
        let git = || git(repo.path(), ["-c", &*loud, "loud"]);
        let mut text = String::new();
        let read = git().stream(100, "").unwrap().read_to_string(&mut text);
        let read = read.map(|_| text).map_err(|error| error.to_string());
        let bytes = git().bytes_up_to(100).map_err(|error| error.to_string());
        [read, bytes.map(|bytes| String::from_utf8(bytes).unwrap())]
    };
    let (sender, ended) = mpsc::channel();
    // On a thread, because a git that waits for its reader never ends.
    thread::spawn(move || {
        for code in [0, 3] {
            sender.send(run(code)).unwrap();
        }
    });

    // Long enough for every machine. A test that passes does not wait for it.
    let next = || ended.recv_timeout(Duration::from_secs(60)).unwrap();
    let (succeeded, failed) = (next(), next());

    for printed in succeeded {
        assert_eq!(printed.as_deref(), Ok("printed\n"));
    }
    for error in failed {
        let error = error.unwrap_err();
        let (_, said) = error.split_once(" failed: ").unwrap();
        assert!(!said.contains(" failed: "), "it is said once: {error}");
        assert_eq!(said.len(), SAID - 1, "without the line break: {said}");
        assert!(said.ends_with("eelast"), "{said}");
    }
}
