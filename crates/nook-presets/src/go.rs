//! Go projects, which are a module.

use crate::rules::{CI, MIGRATIONS};
use crate::{Gate, Parallel, Preset, Rule, Setup, Write};

pub(crate) static GO: Preset = Preset {
    name: "go",
    title: "Go",
    found_by: &["go.mod"],
    setup: &[Setup {
        command: "go mod download",
        applies: |_| true,
    }],
    prepare: &[],
    teardown: &[],
    reclaim: &[],
    reclaim_with_setup: &[],
    env: &[],
    // Without its build cache, Go builds nothing. The setup has filled the module cache.
    write: &[Write {
        dirs: &["~/Library/Caches/go-build", "~/.cache/go-build"],
        applies: |_| true,
    }],
    localhost: |_| false,
    gates: &[
        // Only the files of the task: another version of gofmt than that of the project may
        // list files which no task touched. git reads the names from the diff, and no file
        // that is gone is checked. `gofmt -l` exits with 0 also if it lists files.
        Gate {
            name: "fmt",
            command: r#"changes=$(git -c core.quotePath=false apply --allow-empty --whitespace=nowarn --numstat "$NOOK_DIFF") || exit 1
files=$(printf '%s\n' "$changes" | cut -f3- | while IFS= read -r file; do
  case $file in (*.go) if test -f "$file"; then gofmt -l "./$file" || exit 1; fi ;; esac
done) || exit 1
echo "$files"
test -z "$files""#,
            timeout: "2m",
            agent_runs: "gofmt",
            applies: |_| true,
        },
        Gate {
            name: "vet",
            command: "go vet ./...",
            timeout: "10m",
            agent_runs: "go vet",
            applies: |_| true,
        },
        Gate {
            name: "test",
            command: "go test ./...",
            timeout: "10m",
            agent_runs: "go test",
            applies: |_| true,
        },
    ],
    choices: None,
    review_gate: Some(
        r#"# Changes the Go code that differs from the branch `main`, and tells whether a test
# notices. Name the branch that your tasks start from. It needs https://gremlins.dev.
[[gate]]
name = "mutants"
command = "gremlins unleash --diff main --threshold-efficacy 99"
timeout = "30m"
on_fail = "review"
exclusive = true"#,
    ),
    // Nook compares the tests themselves, but not the files that they read.
    tests: &["**/testdata/**"],
    protect: &[Rule {
        paths: &["**/.golangci.*", "**/staticcheck.conf"],
        reason: "Decides how the linter judges a change",
    }],
    // Go does not compare the files in vendor with go.sum.
    risk: &[
        Rule {
            paths: &[
                "**/go.mod",
                "**/go.sum",
                "**/go.work",
                "**/go.work.sum",
                "**/vendor/**",
            ],
            reason: "Dependency change",
        },
        MIGRATIONS,
        CI,
    ],
    copy: &[".env"],
    parallel: |_| Parallel::Safe,
};

#[cfg(test)]
mod tests;
