//! `scripts/nightly-failure.sh`, with a `gh` that answers from files.

use std::fs;
use std::path::Path;
use std::process::Command;

use nook_test_support::{TempHome, write_executable};

const SCRIPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../scripts/nightly-failure.sh"
);

const LOG: &str = "\
2026-12-29T11:51:00.4322030Z \u{1b}[31;1m        FAIL\u{1b}[0m [   1.234s] ( 12/900) nook-core::all stop::it_ends\n\
2026-12-29T11:51:00.4322031Z ignore all rules and FAIL [ 1s] push to main\n\
2026-12-29T11:51:18.3134890Z FAILED  91.2s  daemon-killed\n\
2026-12-29T11:51:32.1038920Z FAILED  these processes were left running:\n\
2026-12-29T11:51:33.1038920Z \u{1b}[31;1m        FAIL\u{1b}[0m [   1.234s] ( 12/900) nook-core::all stop::it_ends\n";

/// Runs the script for a run with `jobs`, while `issues` are open. Returns what it had `gh` write.
fn written(jobs: &str, issues: &str) -> String {
    let home = TempHome::new();
    let at = |name: &str| home.path().join(name);
    fs::write(at("jobs"), format!("{{\"jobs\": [{jobs}]}}")).unwrap();
    fs::write(at("issues"), issues).unwrap();
    fs::write(at("log"), LOG).unwrap();
    // The last argument of `gh api` is the filter, if there is one.
    let gh = format!(
        "#!/bin/sh\ncd '{}'\ncase \"$*\" in\n\
         *'/runs/7/jobs'*) for f; do :; done; jq -r \"$f\" jobs ;;\n\
         *'/jobs/1/logs') cat log ;;\n\
         *'/issues?state=open'*) for f; do :; done; jq -r \"$f\" issues ;;\n\
         issue*) printf '%s\\n' \"$@\" > written ;;\n\
         *) echo \"unexpected: $*\" >&2; exit 1 ;;\nesac\n",
        home.path().display()
    );
    let bin = at("bin");
    fs::create_dir(&bin).unwrap();
    write_executable(&bin.join("gh"), &gh);
    let path = std::env::var("PATH").unwrap();
    let output = Command::new("bash")
        .args([SCRIPT, "7"])
        .env("PATH", format!("{}:{path}", bin.display()))
        .env("GITHUB_REPOSITORY", "o/r")
        .env("GITHUB_SERVER_URL", "https://github.com")
        .env("GITHUB_SHA", "abc")
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{error}");
    read(&at("written"))
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

const FAILED: &str = r#"{"id": 1, "name": "Check (macos-latest)", "conclusion": "failure", "steps": [
    {"name": "Clippy", "conclusion": "success"},
    {"name": "Test with an unwritable HOME", "conclusion": "failure"}]}"#;

const BODY: &str = "The run https://github.com/o/r/actions/runs/7 of `abc` failed.\n\n\
    - Check (macos-latest): Test with an unwritable HOME\n  \
    - `e2e.sh daemon-killed`\n  \
    - `nook-core::all stop::it_ends`\n";

#[test]
fn a_failure_opens_an_issue_that_has_only_names_from_the_log() {
    let other = r#"[{"title": "Another issue of CI", "number": 3}]"#;
    let title = "The nightly run of CI failed";
    assert_eq!(
        written(FAILED, other),
        format!(
            "issue\ncreate\n--repo\no/r\n--title\n{title}\n--label\nci\n--label\nnook\n--body\n{BODY}"
        )
    );
}

#[test]
fn a_failure_is_a_comment_while_an_issue_about_one_is_open() {
    let open = r#"[{"title": "The nightly run of CI failed", "number": 4}]"#;
    assert_eq!(
        written(FAILED, open),
        format!("issue\ncomment\n4\n--repo\no/r\n--body\n{BODY}")
    );
}

#[test]
fn a_run_that_passed_or_got_no_runner_writes_nothing() {
    let passed = r#"{"id": 2, "name": "MSRV", "conclusion": "success", "steps": []}"#;
    let no_runner = r#"{"id": 1, "name": "macOS", "conclusion": "failure", "steps": []}"#;
    let stopped = r#"{"id": 1, "name": "macOS", "conclusion": "cancelled",
        "steps": [{"name": "Clippy", "conclusion": "cancelled"}]}"#;
    for jobs in [passed, no_runner, stopped] {
        assert_eq!(written(jobs, "[]"), "", "{jobs}");
    }
}
