//! The gate for mutation testing that `nook init` writes as a comment for a Rust
//! project, and the scripts with which CI tests this repository, with the real
//! `cargo mutants`.
//!
//! The tests are ignored unless they are asked for, because they need `cargo-mutants`,
//! and the scripts also `cargo-nextest`. CI installs a pinned version of both.

#[path = "common/cargo.rs"]
mod cargo;
mod common;

use std::env;
use std::fs;
use std::path::Path;
use std::process::Output;

use cargo::{tools, write_small_crate};
use common::StopDaemon;
use nook_core::service::init::Preset;
use nook_test_support::{FakeAgent, TempHome, TestRepo, stderr_of, stdout_of};
use serde_json::Value;

/// What the agent adds, without and with a test.
const FUNCTION: &str = "pub fn triple(x: i32) -> i32 {\n    x * 3\n}\n";
const TEST: &str = "\n#[test]\nfn triples() {\n    assert_eq!(triple(2), 6);\n}\n";

#[test]
#[ignore = "needs cargo-mutants: cargo install cargo-mutants --locked"]
fn a_function_without_a_test_needs_review_and_one_with_a_test_passes() {
    let rust = Preset::named("rust").expect("there is such a kind");
    let gate = rust.review_gate.expect("Rust has the gate");
    for (added, exit_code, state) in [
        (FUNCTION.to_owned(), 6, "needs_review"),
        (format!("{FUNCTION}{TEST}"), 0, "passed"),
    ] {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        write_small_crate(&repo);
        let agent = FakeAgent::new()
            .write("src/lib.rs", &added)
            .write_to(home.path());
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
             [[gate]]\nname = \"test\"\ncommand = \"cargo test\"\n{gate}\n{}",
            agent.path().display(),
            tools(""),
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        let _stop = StopDaemon(&home);
        let nook = |args: &[&str]| {
            home.command(env!("CARGO_BIN_EXE_nook"))
                .args(args)
                .current_dir(repo.path())
                .output()
                .expect("nook should run")
        };

        let run = nook(&["run", "a prompt", "--wait"]);

        let log = stdout_of(&nook(&["task", "log", "1", "mutants"]));
        let shown = format!("{}{}{log}", stdout_of(&run), stderr_of(&run));
        assert_eq!(run.status.code(), Some(exit_code), "{shown}");
        let json: Value = serde_json::from_slice(&nook(&["status", "1", "--json"]).stdout)
            .expect("the output is JSON");
        let task = &json["task"];
        assert_eq!(task["state"], state, "{shown}");
        assert_eq!(task["checks"][1]["on_fail"], "review");
        let missed = log
            .lines()
            .any(|line| line.contains("MISSED") && line.contains("triple"));
        assert_eq!(missed, state == "needs_review", "{shown}");
        if missed {
            assert_eq!(task["checks"][1]["exit_code"], 2);
            let text = stdout_of(&nook(&["status", "1"]));
            assert!(text.contains("logs/1/check-2.{stdout,stderr}"), "{text}");
        }
        let files = home.nook_dir().join("projects/app/logs/1/check-2.files");
        assert!(files.join("mutants.out").is_dir(), "{shown}");

        let clean = nook(&["task", "clean", "1"]);
        assert!(clean.status.success(), "{}", stderr_of(&clean));
        assert!(!home.nook_dir().join("worktrees/app/nook-1").exists());
        // The files stay with the logs and go with them.
        assert!(fs::exists(&files).expect("the path should be checked"));
        let deleted = nook(&["task", "delete-logs", "1"]);
        assert!(deleted.status.success(), "{}", stderr_of(&deleted));
        assert!(!fs::exists(&files).expect("the path should be checked"));
    }
}

/// The packages whose tests `scripts/mutants.sh` runs.
const PACKAGES: [&str; 10] = [
    "nook-agent",
    "nook-cli",
    "nook-client",
    "nook-core",
    "nook-presets",
    "nook-protocol",
    "nook-shell",
    "nook-test-reader",
    "nook-test-support",
    "nook-tui",
];

/// What a change adds to nook-core. Only a test in nook-cli notices a wrong `triple`, and
/// none a wrong `forgotten`.
const CORE: &str = "\
pub fn double(x: i32) -> i32 {
    x * 2
}

pub fn triple(x: i32) -> i32 {
    x * 3
}

pub fn forgotten(x: i32) -> bool {
    x > 7
}

#[test]
fn doubles() {
    assert_eq!(double(3), 6);
}
";
const CLI: &str = "\
#[test]
fn triples() {
    assert_eq!(nook_core::triple(2), 6);
}
";

/// The lists of cargo-mutants that each shard uploads.
const LISTS: [&str; 4] = ["caught.txt", "missed.txt", "timeout.txt", "unviable.txt"];

/// A workspace with small packages that have the names of those in this repository. The
/// branch `change` is checked out and adds [`CORE`] and [`CLI`] to `main`.
fn small_workspace(home: &TempHome) -> TestRepo {
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write(
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/*\"]\nresolver = \"3\"\n",
    );
    repo.write(".gitignore", "target\nmutants.out*\nCargo.lock\n");
    for package in PACKAGES {
        let mut manifest =
            format!("[package]\nname = \"{package}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n");
        if package == "nook-cli" {
            manifest.push_str("[dependencies]\nnook-core = { path = \"../nook-core\" }\n");
        }
        repo.write(format!("crates/{package}/Cargo.toml"), manifest);
        repo.write(format!("crates/{package}/src/lib.rs"), "");
    }
    repo.commit("initial commit");
    repo.git(&["checkout", "-q", "-b", "change"]);
    repo.write("crates/nook-core/src/lib.rs", CORE);
    repo.write("crates/nook-cli/src/lib.rs", CLI);
    repo.commit("a change");
    repo
}

/// Runs a script of this repository in `repo`, with the Cargo of this machine.
fn run_script(home: &TempHome, repo: &TestRepo, name: &str, arguments: &[&str]) -> Output {
    let real_home = env::home_dir().expect("there is a home directory");
    let directory = |name: &str, default: &str| {
        env::var_os(name).map_or_else(|| real_home.join(default), Into::into)
    };
    let scripts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts");
    home.command("bash")
        .arg(scripts.join(name))
        .args(arguments)
        .env("CARGO_HOME", directory("CARGO_HOME", ".cargo"))
        .env("RUSTUP_HOME", directory("RUSTUP_HOME", ".rustup"))
        .env("CARGO_TERM_COLOR", "never")
        .env("NOOK_TEST_TMP", home.path())
        // One after the other, so that the test that starts first is also the first to fail.
        .env("NEXTEST_TEST_THREADS", "1")
        .current_dir(repo.path())
        .output()
        .expect("the script should run")
}

/// What the jobs of CI did for a change.
struct Ci {
    /// The mutants that the first job listed.
    listed: Vec<String>,
    /// The mutants that each shard tried.
    tried: Vec<Vec<String>>,
    /// The job "Mutants".
    report: Output,
}

/// Does what the jobs of CI do for the change since `base`, after what an earlier run left.
fn run_ci(home: &TempHome, repo: &TestRepo, base: &str) -> Ci {
    let results = home.path().join("results");
    let before = home.path().join("before");
    if results.exists() {
        fs::rename(results.join("mutants-result"), &before).expect("the run left something");
        fs::remove_dir_all(&results).expect("the directory should be deleted");
    }
    let list = results.join("mutants-list/mutants.txt");
    let listed = run_script(home, repo, "mutants.sh", &[base, "--list"]);
    assert!(listed.status.success(), "{}", stderr_of(&listed));
    fs::create_dir_all(results.join("mutants-list")).expect("the directory should be created");
    fs::write(&list, &listed.stdout).expect("the list should be written");

    let now = results.join("mutants-list");
    let now = now.to_str().expect("the path is UTF-8");
    if before.exists() {
        // A run for a pull request has the merge of its head checked out.
        let head = repo.git(&["rev-parse", "HEAD~2"]);
        fs::write(before.join("head.txt"), head).expect("the head should be written");
    }
    let before = before.to_str().expect("the path is UTF-8");
    let keeps = run_script(home, repo, "mutants-ci.sh", &["keep", now, before]);
    assert!(keeps.status.success(), "{}", stderr_of(&keeps));
    let list = &format!("{now}/to-try.txt");
    let output = stdout_of(&run_script(home, repo, "mutants-ci.sh", &["shards", list]));
    let shards = output.strip_prefix("shards=").expect("it is the output");
    let shards: Vec<usize> = serde_json::from_str(shards).expect("the shards are JSON");
    let mut result = if shards.is_empty() {
        "skipped"
    } else {
        "success"
    };
    let unchanged = if shards.is_empty() {
        "skipped"
    } else {
        let run = run_script(home, repo, "mutants.sh", &[base, "--only-unchanged"]);
        if run.status.success() {
            "success"
        } else {
            // Any other code than that of a failed test is a fault of the script.
            let shown = format!("{}{}", stdout_of(&run), stderr_of(&run));
            assert_eq!(run.status.code(), Some(100), "{shown}");
            "failure"
        }
    };
    let mut tried = Vec::new();
    for shard in &shards {
        let number = format!("{shard}/{}", shards.len());
        let run = run_script(home, repo, "mutants-ci.sh", &["try", base, now, &number]);
        if !run.status.success() {
            // Any other code than that of a missed mutant is a fault of the script.
            let shown = format!("{}{}", stdout_of(&run), stderr_of(&run));
            assert_eq!(run.status.code(), Some(2), "{shown}");
            result = "failure";
        }
        let artifact = results.join(format!("mutants-shard-{shard}"));
        fs::create_dir(&artifact).expect("the directory should be created");
        let mut mutants = Vec::new();
        for name in LISTS {
            let text = fs::read_to_string(repo.path().join("mutants.out").join(name))
                .expect("cargo-mutants wrote the list");
            mutants.extend(text.lines().map(str::to_owned));
            fs::write(artifact.join(name), text).expect("the list should be written");
        }
        tried.push(mutants);
    }
    let results = results.to_str().expect("the path is UTF-8");
    Ci {
        listed: stdout_of(&listed).lines().map(str::to_owned).collect(),
        tried,
        report: run_script(
            home,
            repo,
            "mutants-ci.sh",
            &["report", results, "success", unchanged, result],
        ),
    }
}

#[test]
#[ignore = "needs cargo-mutants and cargo-nextest"]
fn the_shards_try_every_mutant_once_and_the_report_names_what_no_package_notices() {
    let home = TempHome::new();
    let repo = small_workspace(&home);

    let ci = run_ci(&home, &repo, "main");

    let report = stdout_of(&ci.report);
    assert!(ci.tried.len() > 1, "{:#?}", ci.listed);
    for mutants in &ci.tried {
        assert_ne!(mutants.len(), 0, "{:#?}", ci.tried);
    }
    let mut listed = ci.listed;
    let mut tried = ci.tried.concat();
    listed.sort();
    tried.sort();
    assert_eq!(tried, listed);

    assert_eq!(ci.report.status.code(), Some(1), "{report}");
    let named: Vec<&str> = report
        .lines()
        .filter_map(|line| line.strip_prefix("- `")?.strip_suffix('`'))
        .collect();
    let forgotten: Vec<&str> = listed
        .iter()
        .map(String::as_str)
        .filter(|mutant| mutant.contains("forgotten"))
        .collect();
    assert_ne!(forgotten.len(), 0, "{listed:#?}");
    assert_eq!(named, forgotten, "{report}");
    for mutant in named {
        assert!(
            mutant.starts_with("crates/nook-core/src/lib.rs:10:")
                || mutant.starts_with("crates/nook-core/src/lib.rs:9:"),
            "{mutant}"
        );
    }

    let output = repo.path().join("mutants.out");
    let output = output.to_str().expect("the path is UTF-8");
    let by = stdout_of(&run_script(
        &home,
        &repo,
        "mutants-ci.sh",
        &["caught-by", output],
    ));
    let by: Vec<_> = by
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .collect();
    assert_ne!(by.len(), 0);
    for (test, mutant) in by {
        let expected = if mutant.contains("triple") {
            "nook-cli triples"
        } else {
            "nook-core doubles"
        };
        assert_eq!(test, expected, "{mutant}");
    }

    // Only a test is added, so nothing else is tried again.
    repo.write(
        "crates/nook-cli/tests/forgotten.rs",
        "#[test]\nfn is_above_7() {\n    \
         assert_eq!([7, 8].map(nook_core::forgotten), [false, true]);\n}\n",
    );
    repo.commit("a test");
    let ci = run_ci(&home, &repo, "main");
    let report = stdout_of(&ci.report);
    assert!(ci.report.status.success(), "{report}");
    let mut tried = ci.tried.concat();
    tried.sort();
    assert_eq!(tried, forgotten, "{report}");
    assert!(
        report.contains("were noticed in an earlier run"),
        "{report}"
    );
}

/// Every test notices every mutant, so the one that starts first catches it.
#[test]
#[ignore = "needs cargo-mutants and cargo-nextest"]
fn the_tests_in_the_file_of_a_mutant_run_before_all_others() {
    let home = TempHome::new();
    let repo = small_workspace(&home);
    repo.write(
        "crates/nook-core/src/lib.rs",
        "pub mod first;\npub mod last;\n",
    );
    for (module, number) in [("first", 1), ("last", 2)] {
        let code = format!(
            "pub fn is_{number}(x: i32) -> bool {{\n    x == {number}\n}}\n\n\
             #[test]\nfn notices() {{\n    \
             assert!(crate::first::is_1(1) && !crate::first::is_1(0));\n    \
             assert!(crate::last::is_2(2) && !crate::last::is_2(0));\n}}\n"
        );
        repo.write(format!("crates/nook-core/src/{module}.rs"), code);
    }
    repo.write("crates/nook-cli/src/lib.rs", "");
    repo.commit("two modules");

    let run = run_script(&home, &repo, "mutants.sh", &["main", "--in-place"]);
    let shown = format!("{}{}", stdout_of(&run), stderr_of(&run));
    assert!(run.status.success(), "{shown}");

    let output = repo.path().join("mutants.out");
    let output = output.to_str().expect("the path is UTF-8");
    let arguments = ["caught-by", output];
    let by = stdout_of(&run_script(&home, &repo, "mutants-ci.sh", &arguments));
    assert_eq!(by.lines().count(), 6, "{by}{shown}");
    for line in by.lines() {
        let (test, mutant) = line.split_once('\t').expect("a test and a mutant");
        let module = if mutant.contains("/first.rs:") {
            "first"
        } else {
            "last"
        };
        assert_eq!(test, format!("nook-core {module}::notices"), "{mutant}");
    }
}

/// The test is in a package without a mutant, and seems to catch the mutants of the other one.
#[test]
#[ignore = "needs cargo-mutants and cargo-nextest"]
fn the_report_fails_if_a_test_of_any_package_fails_on_the_unchanged_code() {
    let home = TempHome::new();
    let repo = small_workspace(&home);
    repo.write(
        "crates/nook-tui/src/lib.rs",
        "#[test]\nfn fails() {\n    panic!(\"it fails\");\n}\n",
    );
    repo.commit("a test that fails");

    let ci = run_ci(&home, &repo, "main");

    let report = stdout_of(&ci.report);
    assert_eq!(ci.report.status.code(), Some(1), "{report}");
    assert!(
        report.contains("The tests did not pass on the unchanged code"),
        "{report}"
    );
    // Without the job for the unchanged code, nobody would know.
    assert!(!report.contains("### Missed"), "{report}");
}

#[test]
#[ignore = "needs cargo-mutants and cargo-nextest"]
fn a_change_of_documentation_passes_without_a_shard() {
    let home = TempHome::new();
    let repo = small_workspace(&home);
    let base = repo.head();
    repo.write("README.md", "# Documentation\n");
    repo.commit("a change of documentation");

    let ci = run_ci(&home, &repo, &base);

    assert_eq!(ci.listed, [""; 0]);
    assert_eq!(ci.tried.len(), 0);
    let report = stdout_of(&ci.report);
    assert!(ci.report.status.success(), "{report}");
    assert!(report.contains("The change has no mutants."), "{report}");
}
