//! A test of the conflicts between tasks, through the binary and the daemon, which looks for them by
//! itself.

mod common;

use std::process::Stdio;

use common::{LONG, StopDaemon, succeed, wait_for_details};
use nook_test_support::{TempHome, TestRepo};
use serde_json::{Value, json};

#[test]
fn status_names_the_task_that_changes_the_same_line() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.set_user();
    repo.write("line", "nothing\n").write_nook_toml(
        "[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\n\
         args = [\"-c\", 'echo \"$0\" > line', \"{prompt}\"]\n\
         [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
    );
    repo.commit("initial commit");
    home.register_project("app", repo.path());
    let _stop = StopDaemon(&home);
    let nook = |args: &[&str]| {
        let mut command = home.command(env!("CARGO_BIN_EXE_nook"));
        command.args(args).current_dir(repo.path());
        succeed(
            &command
                .stdin(Stdio::null())
                .output()
                .expect("nook should run"),
        )
    };
    for prompt in ["one", "two"] {
        nook(&["run", prompt, "--wait"]);
    }

    let status = || -> Value {
        let printed = nook(&["status", "2", "--json"]);
        let mut json: Value = serde_json::from_str(&printed).expect("the output is JSON");
        json["task"].take()
    };
    // Without the look of the daemon, there is never one.
    let is_found = |task: &Value| {
        let with = task["conflicts"]["with"].as_array();
        with.is_some_and(|with| !with.is_empty())
    };
    let task = wait_for_details(LONG, &home, 2, status, is_found);

    let with = &task["conflicts"]["with"];
    assert_eq!(with.as_array().map(Vec::len), Some(1), "{with}");
    assert_eq!(with[0]["task"]["id"], json!(1));
    assert_eq!(with[0]["files"], json!(["line"]));
}
