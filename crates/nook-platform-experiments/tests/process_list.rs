//! How long macOS takes to say what runs while many programs start. Linux reads `/proc` instead.
#![cfg(target_os = "macos")]

use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use nix::unistd::{Pid, getpgid, getsid};
use nook_platform_experiments::{os_version, report};

const EXPERIMENT: &str = "process-list";

/// How often each question is asked.
const TIMES: usize = 6;

/// What one line of `ps` has for Nook.
const COLUMNS: &str = "pid=,stat=,lstart=,command=";

fn ps(args: &[&str]) -> String {
    let output = Command::new("/bin/ps").args(args).output().unwrap();
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Asks what `ask` does, and reports how long that took.
fn measure(load: usize, name: &str, ask: impl Fn() -> usize) {
    let mut found = 0;
    let mut times: Vec<Duration> = (0..TIMES)
        .map(|_| {
            let start = Instant::now();
            found = ask();
            start.elapsed()
        })
        .collect();
    times.sort();
    report(
        EXPERIMENT,
        &format!(
            "{load} loops, {name}: {:.3} to {:.3} s, median {:.3} s, {found} found",
            times[0].as_secs_f64(),
            times[TIMES - 1].as_secs_f64(),
            times[TIMES / 2].as_secs_f64(),
        ),
    );
}

#[test]
#[ignore = "slow: it measures and checks no time"]
fn a_list_of_all_processes_and_a_question_about_a_few_while_programs_start() {
    report(EXPERIMENT, &os_version());
    let own = std::process::id().to_string();
    for load in [0, 25, 100] {
        let is_over = AtomicBool::new(false);
        thread::scope(|scope| {
            for _ in 0..load {
                scope.spawn(|| {
                    while !is_over.load(Ordering::Relaxed) {
                        let mut program = Command::new("/usr/bin/true");
                        program.stdout(Stdio::null()).status().unwrap();
                    }
                });
            }
            let lines = |args: &[&str]| ps(args).lines().count();
            measure(load, "all with arguments", || {
                lines(&["-Aww", "-o", COLUMNS])
            });
            measure(load, "all with environment", || {
                lines(&["-AEww", "-o", "pid=,command="])
            });
            measure(load, "all without arguments", || {
                lines(&["-A", "-o", "pid=,ppid="])
            });
            measure(load, "all with their group and state", || {
                lines(&["-A", "-o", "pid=,pgid=,stat="])
            });
            measure(load, "all, and the group and session of each", || {
                let list = ps(&["-A", "-o", "pid=,ppid="]);
                let ids = { list.lines() }.filter_map(|line| line.split_whitespace().next());
                let ids = ids.filter_map(|id| Some(Pid::from_raw(id.parse().ok()?)));
                ids.filter(|id| getpgid(Some(*id)).is_ok() && getsid(Some(*id)).is_ok())
                    .count()
            });
            measure(load, "one with arguments", || {
                lines(&["-ww", "-o", COLUMNS, "-p", &own])
            });
            measure(load, "one with environment", || {
                lines(&["-Eww", "-o", "pid=,command=", "-p", &own])
            });
            // Two of them are there each time, and nobody has the others.
            let few = format!("1,{own},99997,99998");
            measure(load, "a few with arguments", || {
                lines(&["-ww", "-o", COLUMNS, "-p", &few])
            });
            measure(load, "a few with environment", || {
                lines(&["-Eww", "-o", "pid=,command=", "-p", &few])
            });
            is_over.store(true, Ordering::Relaxed);
        });
    }
}
