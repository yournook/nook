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
mod tests {
    use std::process::Command;

    use crate::fixture::{allowed, file, gates, needs_localhost, setup, writes};

    #[test]
    fn a_module_is_downloaded_formatted_vetted_and_tested() {
        let file = file("go", &[("go.mod", "module example.com/small\n")]);
        assert_eq!(setup(&file), Some("go mod download"));
        let gates = gates(&file);
        let (fmt, _) = gates[0];
        assert_eq!(fmt, "fmt");
        let others = [("vet", "go vet ./..."), ("test", "go test ./...")];
        assert_eq!(gates[1..], others);
        assert_eq!(allowed(&file), ["gofmt", "go vet", "go test"]);
        let caches = ["~/Library/Caches/go-build", "~/.cache/go-build"];
        assert_eq!(writes(&file), caches);
        assert!(!needs_localhost(&file));
    }

    #[test]
    fn the_gate_for_the_format_looks_only_at_the_go_files_of_the_task() {
        if Command::new("gofmt").arg("-h").output().is_err() {
            eprintln!("skipped: gofmt is not on PATH");
            return;
        }
        let file = file("go", &[]);
        let (_, gate) = gates(&file)[0];
        let good = "package p\n";
        let bad = "package p\nfunc  F( ) {}\n";
        // Each task writes a content to a file, or removes it.
        for (changes, passes, listed) in [
            (&[][..], true, ""),
            (&[("notes.txt", Some(bad))], true, ""),
            (&[("new.go", Some(good))], true, ""),
            (&[("old.go", None)], true, ""),
            (&[("new.go", Some(bad))], false, "./new.go"),
            (&[("old.go", Some(bad))], true, ""),
            (&[("a b/é c.go", Some(bad))], false, "./a b/é c.go"),
            (&[("new.go", Some("not Go\n"))], false, ""),
        ] {
            // `old.go` is not formatted before the task, so writing `bad` changes nothing.
            let dir = tempfile::tempdir().unwrap();
            let git = |args: &[&str]| {
                let mut git = Command::new("git");
                git.arg("-C").arg(dir.path()).args([
                    "-c",
                    "user.name=Dev",
                    "-c",
                    "user.email=d@example.com",
                ]);
                let output = git.args(args).output().unwrap();
                assert!(output.status.success(), "{args:?}: {output:?}");
                output.stdout
            };
            std::fs::write(dir.path().join("old.go"), bad).unwrap();
            git(&["init", "--quiet"]);
            git(&["add", "."]);
            git(&["commit", "--quiet", "--message=start"]);
            for (name, content) in changes {
                let path = dir.path().join(name);
                if let Some(content) = content {
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(path, content).unwrap();
                } else {
                    std::fs::remove_file(path).unwrap();
                }
            }
            git(&["add", "--all"]);
            let diff = dir.path().join(".git/task.diff");
            std::fs::write(&diff, git(&["diff", "--cached", "--no-renames"])).unwrap();

            let mut shell = Command::new("/bin/sh");
            shell.args(["-c", gate]).env("NOOK_DIFF", &diff);
            let output = shell.current_dir(dir.path()).output().unwrap();

            assert_eq!(output.status.success(), passes, "{changes:?}: {output:?}");
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), listed);
        }
    }
}
