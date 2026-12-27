use std::process::Command;

use crate::fixture::{allowed, file, gates, needs_localhost, run_gate, setup, writes};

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
        let output = run_gate(gate, &[("old.go", bad)], changes);
        assert_eq!(output.status.success(), passes, "{changes:?}: {output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), listed);
    }
}
