//! Counts the processes of git that the tests of a crate start, and measures their time.
//!
//! ```text
//! cargo test -p nook-test-support --test git_processes -- --ignored --nocapture
//! ```
//!
//! counts those of `nook-core` and of `nook-cli` at the same time. The numbers of processes
//! do not depend on that, but the times do, so add `--test-threads=1` to compare them.
//!
//! A program with the name `git`, first in `PATH`, lets the real git write down each of its
//! processes with trace2, also those that git starts itself, and who started it:
//! - `fixture`: a helper of this crate, such as `TestRepo`.
//! - `nook`: `Git::new` in `nook-core`, in the test itself or in the daemon under test.
//! - `script`: everything else, such as a fake agent.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

use nook_test_support::{TempHome, write_executable};
use serde_json::Value;

/// Options of git before the subcommand that have a value.
const WITH_VALUE: [&str; 2] = ["-C", "-c"];

#[test]
#[ignore = "measures, and runs all tests of nook-core"]
fn of_nook_core() {
    count("nook-core");
}

#[test]
#[ignore = "measures, and runs all tests of nook-cli"]
fn of_nook_cli() {
    count("nook-cli");
}

fn count(package: &str) {
    let home = TempHome::new();
    let trace = home.path().join("trace");
    let path = std::env::var("PATH").unwrap();
    let real = std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|git| git.is_file())
        .unwrap();
    write_wrapper(&home.path().join("git"), &real, &trace);
    let cargo = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO"));
        command
            .args(["test", "--locked", "--package", package])
            .args(args)
            .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
        command
    };
    assert!(cargo(&["--no-run"]).status().unwrap().success());

    let start = Instant::now();
    // That test reads the trace of its own `git`, and the program that is written here keeps it.
    let skip = "a_small_task_does_not_ask_git_over_and_over_again";
    let output = cargo(&["--no-fail-fast", "--", "--skip", skip])
        .env("PATH", format!("{}:{path}", home.path().display()))
        .output()
        .unwrap();
    let seconds = start.elapsed().as_secs_f64();

    let printed = String::from_utf8_lossy(&output.stdout);
    let results = printed.lines().filter(|line| {
        line.starts_with("test result:") || line.ends_with("FAILED") || line.contains("panicked")
    });
    let results: Vec<&str> = results.collect();
    let trace = std::fs::read_to_string(&trace).unwrap();
    println!(
        "{package}: {seconds:.1} s\n{}\n{}",
        results.join("\n"),
        table(&trace)
    );
    assert!(output.status.success(), "{printed}");
}

fn write_wrapper(path: &Path, real: &Path, trace: &Path) {
    let script = format!(
        r#"#!/bin/sh
if [ "$GIT_GRAFT_FILE" = /dev/null ]; then
    who=nook
elif [ "$1" = -C ] && [ "$GIT_CONFIG_NOSYSTEM" = 1 ]; then
    who=fixture
else
    who=script
fi
GIT_TRACE2_EVENT='{}' GIT_TRACE2_PARENT_SID=$who exec '{}' "$@"
"#,
        trace.display(),
        real.display()
    );
    write_executable(path, &script);
}

/// The processes by who started them and by subcommand, and how many of those of Nook ran
/// with the same arguments in the same directory as an earlier one.
fn table(trace: &str) -> String {
    let mut processes: BTreeMap<(&str, String), usize> = BTreeMap::new();
    let mut same: HashMap<Vec<String>, usize> = HashMap::new();
    for line in trace.lines() {
        let event: Value = serde_json::from_str(line).unwrap();
        if event["event"] != "start" {
            continue;
        }
        let argv: Vec<String> = serde_json::from_value(event["argv"].clone()).unwrap();
        // `<who>/<process>`, and `/<process>` once more for each git in between.
        let session = event["sid"].as_str().unwrap();
        let who = match session.split('/').collect::<Vec<_>>()[..] {
            ["nook", _] => "nook",
            ["fixture", _] => "fixture",
            ["script", _] => "script",
            ["fixture", ..] => "git for fixture",
            ["nook", ..] => "git for nook",
            _ => "git for script",
        };
        *processes.entry((who, subcommand(&argv))).or_default() += 1;
        if who == "nook" {
            *same.entry(argv).or_default() += 1;
        }
    }
    let mut again: BTreeMap<String, usize> = BTreeMap::new();
    for (argv, times) in same {
        *again.entry(subcommand(&argv)).or_default() += times - 1;
    }

    let mut text = format!("{:>7} in all\n", processes.values().sum::<usize>());
    let mut rows: Vec<_> = processes.iter().collect();
    rows.sort_by_key(|((who, _), number)| (*who, std::cmp::Reverse(**number)));
    let mut shown = "";
    for ((who, subcommand), number) in rows {
        if shown != *who {
            let of_who = processes.iter().filter(|((other, _), _)| other == who);
            let sum: usize = of_who.map(|(_, number)| number).sum();
            writeln!(text, "{sum:>7} {who}").unwrap();
            shown = who;
        }
        let again = again.get(subcommand).filter(|_| *who == "nook");
        let again = again.map(|times| format!(", {times} of them again"));
        let again = again.unwrap_or_default();
        writeln!(text, "{number:>15} {subcommand}{again}").unwrap();
    }
    text
}

/// The subcommand, with its first argument if that says what it does.
fn subcommand(argv: &[String]) -> String {
    let program = argv.first().map(|program| Path::new(program).file_name());
    // Such as `git-receive-pack`, which a push starts in the other repository.
    if let Some(name) = program.flatten().and_then(|name| name.to_str())
        && let Some(of_git) = name.strip_prefix("git-")
    {
        return of_git.to_owned();
    }
    let mut rest = argv.iter().skip(1);
    while let Some(arg) = rest.next() {
        if WITH_VALUE.contains(&arg.as_str()) {
            rest.next();
        } else if !arg.starts_with('-') {
            let says_more = matches!(arg.as_str(), "worktree" | "remote" | "rev-parse" | "config");
            let next = rest.next().filter(|_| says_more);
            let next = next.filter(|next| !next.contains('/') && next.len() < 30);
            return next.map_or_else(|| arg.clone(), |next| format!("{arg} {next}"));
        }
    }
    "without a subcommand".to_owned()
}
