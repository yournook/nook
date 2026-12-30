//! Tests of `nook project history`, through the binary and the daemon. They protect
//! `docs/project-history.md#what-the-command-shows` and `docs/status-json/project-history.md`.

mod common;

use common::{StopDaemon, succeed};
use nook_client::{Attempt, attempt};
use nook_core::service::protocol::{Request, Response};
use nook_core::system::paths::NookDir;
use nook_test_support::{TempHome, TestRepo};
use serde_json::Value;

const DOCUMENT: &str = include_str!("../../../docs/status-json/project-history.md");

/// The lines of `text` without the times of day, and without those that name a day, of which there
/// are some if the test runs over midnight.
fn without_times(text: &str) -> Vec<&str> {
    let has_time = |line: &&str| line.as_bytes().get(2) == Some(&b':');
    { text.lines().filter(has_time) }
        .map(|line| &line[5..])
        .collect()
}

#[test]
fn each_stop_and_start_stays_in_the_history_also_with_another_daemon() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("app"));
    repo.set_user();
    repo.write_nook_toml("");
    repo.commit("initial commit");
    home.register_project("app", repo.path());
    let _stop = StopDaemon(&home);
    let nook = |args: &[&str]| {
        let mut command = home.command(env!("CARGO_BIN_EXE_nook"));
        let output = command.args(args).current_dir(repo.path()).output();
        succeed(&output.expect("nook should run"))
    };
    let nothing = "no stop of the project \"app\" is known\n";
    assert_eq!(nook(&["project", "history"]), nothing);

    nook(&["project", "stop", "--reason", "the disk is full"]);
    nook(&["daemon", "stop"]);
    nook(&["project", "start"]);
    nook(&["daemon", "stop"]);
    nook(&["project", "stop"]);

    let expected = [
        "  ‖ stopped     by you: the disk is full",
        "  ↻ started     by you",
        "  ‖ stopped     by you",
    ];
    assert_eq!(without_times(&nook(&["project", "history"])), expected);
    let by_name = nook(&["project", "history", "app"]);
    assert_eq!(without_times(&by_name), expected);

    // A client whose list of the projects is old can ask for one that is gone.
    let dir = NookDir::new(home.nook_dir());
    let Ok(Attempt::Ready(mut connection)) = attempt(&dir) else {
        panic!("the daemon should answer");
    };
    let project = "gone".parse().expect("it is a name");
    let answer = connection.request(&Request::ShowProjectHistory { project });
    let Ok(Response::Error { message, .. }) = answer else {
        panic!("expected an error, got {answer:?}");
    };
    assert!(message.contains("gone"), "{message}");

    let printed = nook(&["project", "history", "--json"]);
    let mut json: Value = serde_json::from_str(&printed).expect("the output is JSON");
    let entries = json["entries"].as_array_mut().expect("there is a list");
    let mut before = 1;
    // The document has one entry a minute.
    for (entry, minute) in entries.iter_mut().zip(0_u64..) {
        let at = entry["at_ms"].as_u64().expect("a number");
        assert!(at >= before, "{at} is before {before}");
        before = at;
        entry["at_ms"] = (1_800_000_000_000 + minute * 60_000).into();
    }
    let example = DOCUMENT.split("```json\n").nth(1).expect("an example");
    let example = example.split("```").next().expect("split yields one part");
    let documented: Value = serde_json::from_str(example).expect("valid JSON");
    assert_eq!(
        json, documented,
        "update docs/status-json/project-history.md"
    );
    let fields = documented["entries"][0].as_object().expect("an object");
    let around = documented.as_object().expect("an object");
    for key in fields.keys().chain(around.keys()) {
        assert!(DOCUMENT.contains(&format!("| `{key}` |")), "{key}");
    }
}
