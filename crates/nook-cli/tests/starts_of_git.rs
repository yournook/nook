//! How often Nook starts Git for a small task. Each start takes some milliseconds, and more while
//! several tasks run.
//!
//! The limit is well above what is needed, so it fails only if something asks Git over and over
//! again.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use common::{StopDaemon, project, repo, succeed};
use nook_test_support::{FakeAgent, TempHome};
use serde_json::Value;

/// The most starts for two tasks that pass, of which one is dropped. They need about 140.
const LIMIT: usize = 250;

/// What a Git starts itself does not count.
fn questions(trace: &Path, home: &Path) -> BTreeMap<String, usize> {
    let mut questions = BTreeMap::new();
    for file in fs::read_dir(trace).expect("the trace should be there") {
        let file = file.expect("the trace should be listed").path();
        let text = fs::read_to_string(file).expect("the trace should be read");
        let events = text.lines().filter_map(|line| {
            // The last line of a Git that still runs can be cut off.
            serde_json::from_str::<Value>(line).ok()
        });
        let start = { events.into_iter() }.find(|event| event["event"] == "start");
        let Some(start) = start.filter(|it| !it["sid"].to_string().contains('/')) else {
            continue;
        };
        let args = start["argv"].as_array().expect("it has arguments");
        let mut args = args.iter().filter_map(Value::as_str).skip(1).peekable();
        // Where Git runs, and with which settings.
        while args.next_if(|arg| ["-C", "-c"].contains(arg)).is_some() {
            args.next();
        }
        let question = args.collect::<Vec<_>>().join(" ");
        let question = question.replace(&home.display().to_string(), "~");
        *questions.entry(question).or_default() += 1;
    }
    questions
}

#[test]
fn a_small_task_does_not_ask_git_over_and_over_again() {
    let home = TempHome::new();
    let _stop = StopDaemon(&home);
    let trace: PathBuf = home.path().join("trace");
    fs::create_dir(&trace).expect("the directory should be created");
    // The Git of the tasks has only the variables of the login shell.
    let export = format!("export GIT_TRACE2_EVENT='{}'\n", trace.display());
    fs::write(home.path().join(".profile"), export).expect("the profile should be written");
    let agent = FakeAgent::new().write("one.rs", "#[test]\nfn one() {}\n");
    let agent = agent.write("two.rs", "#[test]\nfn two() {}\n");
    let agent = agent.write_to(home.path());
    let repo = repo(&home, "repo");
    repo.set_user();
    let agent = agent.path().display();
    let config = format!(
        "[[agent]]\nname = \"fake\"\ncommand = \"{agent}\"\n\
         [[gate]]\nname = \"test\"\ncommand = \"true\"\n"
    );
    repo.write_nook_toml(&config).commit("configure");
    home.register_project(project().as_str(), repo.path());
    let nook = |args: &[&str]| {
        let mut nook = home.command(env!("CARGO_BIN_EXE_nook"));
        nook.env("SHELL", "/bin/sh")
            .env("GIT_TRACE2_EVENT", &trace)
            .args(args)
            .current_dir(repo.path());
        succeed(&nook.output().expect("nook should run"))
    };

    nook(&["run", "one", "--wait"]);
    nook(&["run", "two", "--wait"]);
    let count_of = |beginning: &str| -> usize {
        let questions = questions(&trace, home.path());
        let of_them = questions.iter().filter(|it| it.0.starts_with(beginning));
        of_them.map(|(_, count)| count).sum()
    };
    let files = count_of("cat-file --batch-command");
    assert_eq!(files, 2, "one for the files of a task");
    let messages = count_of("cat-file --batch") - files;
    assert_eq!(messages, 2, "one for the messages of its commits");
    let looks = count_of("status ");
    for command in ["log", "diff"] {
        nook(&["task", command, "2"]);
    }
    assert_eq!(count_of("status "), looks, "neither shows the worktree");
    nook(&["status", "2"]);
    assert!(count_of("status ") > looks, "this does");
    nook(&["task", "drop", "1"]);

    let questions = questions(&trace, home.path());
    let count: usize = questions.values().sum();
    let mut listed: Vec<_> = questions
        .iter()
        .map(|(asked, count)| (count, asked))
        .collect();
    listed.sort_by(|one, other| other.cmp(one));
    let listed = listed
        .iter()
        .map(|(count, asked)| format!("{count:4} {asked}\n"));
    let listed: String = listed.collect();
    println!("{count} starts of Git:\n{listed}");
    // Without a trace, nothing would ever be too much.
    assert!(count > 20, "only {count} starts were seen:\n{listed}");
    assert!(count <= LIMIT, "{count} starts of Git:\n{listed}");
}
