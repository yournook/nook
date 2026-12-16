//! Takes an exclusive lock on the file given as the first argument, the way
//! the daemon's single-instance lock (#9) would, then waits to be killed.
//!
//! With a second argument `--spawn-child`, it also starts `sleep 600` in its
//! own process group, as the daemon starts agents, and prints the child's PID.
//! It prints `locked` once it holds the lock.

use std::fs::OpenOptions;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::thread;

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .expect("usage: lock-holder <file> [--spawn-child]");
    let spawn_child = args.next().as_deref() == Some("--spawn-child");

    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .expect("the lock file should open");
    file.try_lock().expect("the lock should be free");

    if spawn_child {
        #[allow(
            clippy::zombie_processes,
            reason = "the holder never exits on its own; the test kills it and its child"
        )]
        let child = Command::new("sleep")
            .arg("600")
            .stdin(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("the child should start");
        println!("child {}", child.id());
    }
    println!("locked");
    loop {
        thread::park();
    }
}
