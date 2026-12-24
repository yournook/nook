//! The `nook.toml` of this repository, with which Nook is developed.

use std::fs;
use std::path::{Path, PathBuf};

use nook_core::config::{Config, ConfigFile, Settings};
use nook_test_support::git;

/// The commands that only CI runs.
const ONLY_IN_CI: [&str; 8] = [
    // The mutation tests, which are too slow for the machine of a developer.
    "cargo install \"cargo-mutants@$CARGO_MUTANTS_VERSION\" \"cargo-nextest@$CARGO_NEXTEST_VERSION\" --locked",
    "scripts/mutants.sh 'HEAD^1' --list > mutants.txt",
    "bash scripts/mutants-ci.sh shards mutants.txt >> \"$GITHUB_OUTPUT\"",
    "scripts/mutants.sh 'HEAD^1' --in-place --shard \"$SHARD\" --sharding round-robin",
    "bash scripts/mutants-ci.sh report results \"$LISTED\" \"$TRIED\" | tee \"$GITHUB_STEP_SUMMARY\"",
    // Needs an installed cargo-mutants.
    "cargo test -p nook-cli --test mutants --locked -- --ignored",
    // Needs the oldest supported toolchain.
    "cargo check --workspace --all-targets --locked",
    // Needs Lean, which nobody has to install to work on Nook.
    "bash formal/ci.sh \"$BASE\"",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn config() -> Config {
    let text = fs::read_to_string(root().join("nook.toml")).expect("there is a nook.toml");
    let settings = Settings::parse(ConfigFile::Project, &text).expect("the nook.toml is valid");
    Config::merge(Settings::default(), settings)
}

#[test]
fn every_protected_or_risky_path_matches_a_tracked_file() {
    // `cargo mutants` runs the tests in a copy of the files without Git.
    if !root().join(".git").exists() {
        return;
    }
    let files = git(&root(), &["ls-files", "-z"]);
    let config = config();
    let protected = config.protect.iter().flat_map(|rule| &rule.paths);
    let risky = config.risk.iter().flat_map(|rule| &rule.paths);
    let patterns: Vec<_> = protected.chain(risky).collect();
    assert_ne!(patterns.len(), 0, "no path is protected or risky");
    for pattern in patterns {
        assert!(
            files.split('\0').any(|file| pattern.matches(file)),
            "{pattern} matches no tracked file"
        );
    }
}

#[test]
fn every_clippy_toml_is_protected() {
    if !root().join(".git").exists() {
        return;
    }
    let files = git(&root(), &["ls-files", "-z"]);
    let lints: Vec<_> = files
        .split('\0')
        .filter(|file| file.ends_with("clippy.toml"))
        .collect();
    assert_ne!(lints.len(), 0, "no crate has a clippy.toml");
    let config = config();
    for file in lints {
        let mut patterns = config.protect.iter().flat_map(|rule| &rule.paths);
        assert!(
            patterns.any(|pattern| pattern.matches(file)),
            "{file} is not protected"
        );
    }
}

#[test]
fn the_gates_are_the_commands_of_ci() {
    let workflow = fs::read_to_string(root().join(".github/workflows/ci.yml")).expect("CI exists");
    let mut in_ci: Vec<&str> = workflow
        .lines()
        .filter_map(|line| {
            line.trim_start()
                .trim_start_matches("- ")
                .strip_prefix("run: ")
        })
        .collect();
    let config = config();
    let mut expected: Vec<&str> = config
        .gates
        .iter()
        .map(|gate| gate.command.as_str())
        .chain(ONLY_IN_CI)
        .collect();
    in_ci.sort_unstable();
    // The jobs for Linux and macOS run the same commands.
    in_ci.dedup();
    expected.sort_unstable();
    assert_eq!(in_ci, expected);
}

/// A file that `tests/all/main.rs` does not name is not compiled, and its tests
/// never run.
#[test]
fn every_test_file_belongs_to_a_test_binary() {
    for name in ["nook-cli", "nook-core"] {
        let package = root().join("crates").join(name);
        let read = |path: &str| fs::read_to_string(package.join(path)).expect("the file exists");
        let (main, manifest) = (read("tests/all/main.rs"), read("Cargo.toml"));
        for entry in fs::read_dir(package.join("tests")).expect("there are tests") {
            let path = entry.expect("the entry is readable").path();
            if path.extension().is_some_and(|extension| extension == "rs") {
                let file = path.file_name().expect("the file has a name").display();
                assert!(
                    main.contains(&format!("#[path = \"../{file}\"]"))
                        || manifest.contains(&format!("path = \"tests/{file}\"")),
                    "{name}/tests/all/main.rs does not name {file}"
                );
            }
        }
    }
}
