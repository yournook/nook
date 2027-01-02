use nook_words::{Language, with_language};

use super::*;

fn special(kind: SignalKind, subject: Subject, detail: &str) -> Option<String> {
    let signal = Signal {
        kind,
        subject: Some(subject),
        detail: detail.to_owned(),
    };
    signal.special()
}

fn file(path: &str, line: Option<u32>) -> Subject {
    Subject::File {
        path: path.to_owned(),
        line,
    }
}

#[test]
fn of_a_rule_only_its_own_words_are_left() {
    let protected = "the protected file docs/auth.md changed (Specs are approved by humans)";
    let risky = "the risk is high because docs/auth.md changed (Logins (all of them))";
    let of = |kind, detail| special(kind, file("docs/auth.md", None), detail);
    assert_eq!(
        of(SignalKind::ProtectedFileChanged, protected).as_deref(),
        Some("Specs are approved by humans")
    );
    assert_eq!(
        of(SignalKind::HighRisk, risky).as_deref(),
        Some("Logins (all of them)")
    );
    for other in [
        "",
        "It is protected",
        "the protected file docs/auth.md changed ()",
    ] {
        assert_eq!(of(SignalKind::ProtectedFileChanged, other), None, "{other}");
    }
    let own = "the protected file nook.toml changed (it sets how nook runs and checks tasks)";
    let german = with_language(Language::German, || {
        special(
            SignalKind::ProtectedFileChanged,
            file("nook.toml", None),
            own,
        )
    });
    assert!(!german.unwrap().contains("it sets"));
}

#[test]
fn the_path_is_not_said_again() {
    let weakened = |path: &str, detail: &str| {
        special(SignalKind::TestWeakened, file(path, Some(12)), detail).unwrap()
    };
    assert_eq!(
        weakened("src/a.rs", "the test adds at src/a.rs:12 is ignored now"),
        "the test adds at line 12 is ignored now"
    );
    // It is a part of another path, or of a word.
    assert_eq!(
        weakened(
            "a",
            "the test a_b was removed from a:12 and added at src/a:12 and a/b"
        ),
        "the test a_b was removed from line 12 and added at src/a:12 and a/b"
    );
    let detail = "the tests in a.rs were not compared, because in the base commit it is broken";
    assert_eq!(
        special(SignalKind::TestsNotCompared, file("a.rs", None), detail).unwrap(),
        "the tests in this file were not compared, because in the base commit it is broken"
    );
}

#[test]
fn the_name_of_a_gate_is_not_said_again() {
    let gate = || Subject::Check {
        name: "unit test".to_owned(),
    };
    let changed = "the check \"unit test\" passed in run 1 and failed in this run";
    assert_eq!(
        special(SignalKind::ResultChanged, gate(), changed).unwrap(),
        "the check passed in run 1 and failed in this run"
    );
    let empty = "the gate \"unit test\" ran no test";
    assert_eq!(special(SignalKind::NoTestRan, gate(), empty), None);
}
