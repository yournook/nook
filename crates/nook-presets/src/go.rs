//! Go projects, which are a module.

use crate::rules::{CI, MIGRATIONS};
use crate::{Gate, Preset, Rule, Setup};

pub(crate) static GO: Preset = Preset {
    name: "go",
    title: "Go",
    found_by: &["go.mod"],
    setup: &[Setup {
        command: "go mod download",
        applies: |_| true,
    }],
    gates: &[
        // `gofmt -l` exits with 0 also if it lists files. The names are printed for whoever
        // has to fix them, and a file that gofmt cannot read fails the gate too.
        Gate {
            name: "fmt",
            command: r#"files=$(gofmt -l .) && echo "$files" && test -z "$files""#,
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
    review_gate: None,
    tests: &["**/*_test.go", "**/testdata/**"],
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
};

#[cfg(test)]
mod tests {
    use std::process::Command;

    use crate::fixture::{allowed, file, gates, setup};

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
    }

    #[test]
    fn the_gate_for_the_format_looks_at_what_gofmt_lists() {
        let file = file("go", &[]);
        let (_, command) = gates(&file)[0];
        // A function of the shell stands for gofmt, which not every machine has.
        for (gofmt, passes, printed) in [
            ("true", true, "\n"),
            ("printf 'a.go\\nb c.go\\n'", false, "a.go\nb c.go\n"),
            ("return 2", false, ""),
        ] {
            let script = format!("gofmt() {{ test \"$*\" = '-l .' && {gofmt}; }}\n{command}");
            let shell = Command::new("/bin/sh").args(["-c", &script]).output();
            let shell = shell.unwrap();
            assert_eq!(shell.status.success(), passes, "{gofmt}");
            assert_eq!(String::from_utf8(shell.stdout).unwrap(), printed);
        }
    }
}
