//! Rust projects, which Cargo builds.

use crate::rules::CI;
use crate::{Gate, Parallel, Preset, Rule};

pub(crate) static RUST: Preset = Preset {
    name: "rust",
    title: "Rust",
    found_by: &["Cargo.toml"],
    setup: &[],
    prepare: &[],
    teardown: &[],
    reclaim: &["target"],
    reclaim_with_setup: &[],
    env: &[],
    // Cargo writes to its home only what it downloads, which the sandbox does not let it do.
    write: &[],
    localhost: |_| false,
    // --all and --workspace also cover the other packages if the top directory has one itself.
    gates: &[
        Gate {
            name: "fmt",
            command: "cargo fmt --all --check",
            timeout: "2m",
            agent_runs: "cargo fmt",
            applies: |_| true,
        },
        Gate {
            name: "clippy",
            command: "cargo clippy --workspace --all-targets -- -D warnings",
            timeout: "10m",
            agent_runs: "cargo clippy",
            applies: |_| true,
        },
        Gate {
            name: "test",
            command: "cargo test --workspace",
            timeout: "10m",
            agent_runs: "cargo test",
            applies: |_| true,
        },
    ],
    choices: None,
    review_gate: Some(
        r#"# Changes the code that the task added, and tells whether a test notices. It needs
# https://mutants.rs.
[[gate]]
name = "mutants"
command = 'cargo mutants --in-diff "$NOOK_DIFF" --output "$NOOK_CHECK_DIR"'
timeout = "30m"
on_fail = "review"
exclusive = true"#,
    ),
    // Nook compares the tests themselves, but not the snapshots of insta that they read.
    tests: &["**/*.snap"],
    // Each of them can turn a gate off, also when a task adds it. The configuration of Cargo
    // can name another program that runs the tests, for example.
    protect: &[Rule {
        paths: &[
            "**/.cargo/**",
            "**/clippy.toml",
            "**/.clippy.toml",
            "**/rustfmt.toml",
            "**/.rustfmt.toml",
            "rust-toolchain",
            "rust-toolchain.toml",
        ],
        reason: "Decides how the gates judge a change",
    }],
    risk: &[
        Rule {
            paths: &["Cargo.lock", "**/Cargo.toml"],
            reason: "Dependency or lint change",
        },
        CI,
    ],
    copy: &[".env"],
    parallel: |_| Parallel::Safe,
};
