use nook_protocol::event::{DiffSummary, HeardOfRefs, RefChange, RefsChanged, Subject};

use crate::run::judgment::Facts;
use crate::run::judgment::tests::facts;

fn change(name: &str, new: &str) -> RefChange {
    RefChange {
        name: name.to_owned(),
        old: None,
        new: Some(new.to_owned()),
    }
}

/// The subject and the detail of each signal about what `changed`.
fn found(changed: &[RefsChanged]) -> Vec<(Subject, String)> {
    let diff = DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: Vec::new(),
    };
    let signals = facts(&diff, |facts| {
        super::detect(&Facts {
            ref_changes: changed,
            ..*facts
        })
    });
    let signals = signals.into_iter();
    let found = signals.map(|signal| (signal.subject.unwrap(), signal.detail));
    found.collect()
}

#[test]
fn all_refs_of_a_run_are_one_signal_and_a_setting_is_its_own() {
    let (a, b) = (
        change("refs/heads/a", "c0ffee"),
        change("refs/tags/b", "ba5e"),
    );
    let setting = change("config core.bare", "0ff");
    let run = |changes: &[&RefChange]| RefsChanged {
        changes: changes.iter().map(|&change| change.clone()).collect(),
        pulled: vec![change("refs/heads/pulled", "c0ffee")],
        heard: HeardOfRefs::NoChange,
    };

    // Compared after the agent and again after the checks.
    let found = found(&[run(&[&setting, &a]), run(&[&setting, &a, &b])]);

    let [(of_setting, about_setting), (of_refs, about_refs)] = &found[..] else {
        panic!("{found:?}");
    };
    assert_eq!(of_setting.to_string(), "config core.bare");
    assert_eq!(about_setting, "config core.bare changed while the task ran");
    assert_eq!(*of_refs, Subject::Refs { refs: vec![a, b] });
    assert_eq!(
        about_refs,
        "2 branches or tags changed while the task ran, probably by you or another program, \
         because Nook heard of nothing that the agent ran to do this: refs/heads/a, \
         refs/tags/b"
    );
}

#[test]
fn each_run_says_what_was_heard_of_its_own_agent() {
    let heard = [
        (HeardOfRefs::Change, "a", "probably by the agent,"),
        (HeardOfRefs::NoChange, "b", "probably by you"),
        (HeardOfRefs::Nothing, "c", "by the agent, by you, or"),
    ];
    let runs = heard.map(|(heard, name, _)| RefsChanged {
        changes: vec![change(&format!("refs/heads/{name}"), "c0ffee")],
        pulled: Vec::new(),
        heard,
    });

    let found = found(&runs);

    assert_eq!(found.len(), heard.len());
    for ((_, name, who), (subject, detail)) in heard.iter().zip(found) {
        let start = format!("refs/heads/{name} was created at c0ffee while the task ran, {who}");
        assert_eq!(subject.to_string(), format!("refs/heads/{name}"));
        assert!(detail.starts_with(&start), "{detail}");
    }
}
