//! Other branches or tags, or shared Git settings, changed while the task ran.
//!
//! Nook cannot tell for certain whether the agent or a person changed a ref, so all of them are
//! one signal that says what probably happened. If what was heard of the agents of several runs
//! differs, there is one for each. What is known to be from elsewhere is not here, see
//! [`refs`](crate::refs). A setting is here only if it changed in an earlier run, because the
//! run itself ends in an Error.

use std::collections::{BTreeMap, BTreeSet};

use super::Facts;
use crate::event::{HeardOfRefs, RefChange, Signal, SignalKind, Subject};

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    // The refs are compared twice in a run, and again in every later one.
    let mut settings: BTreeSet<&RefChange> = BTreeSet::new();
    let mut refs: BTreeMap<HeardOfRefs, BTreeSet<&RefChange>> = BTreeMap::new();
    for changed in facts.ref_changes {
        for change in &changed.changes {
            if change.name.starts_with("refs/") {
                refs.entry(changed.heard).or_default().insert(change);
            } else {
                settings.insert(change);
            }
        }
    }
    let settings = settings
        .into_iter()
        .map(|change| signal(of_one(change), format!("{change} while the task ran")));
    let refs = refs.into_iter().map(|(heard, changes)| {
        let changes = Vec::from_iter(changes);
        let probably = probably(heard);
        if let [change] = changes[..] {
            let detail = format!("{change} while the task ran, {probably}");
            return signal(of_one(change), detail);
        }
        let names: Vec<&str> = changes.iter().map(|change| &*change.name).collect();
        let detail = format!(
            "{} branches or tags changed while the task ran, {probably}: {}",
            names.len(),
            names.join(", ")
        );
        let refs = changes.into_iter().cloned().collect();
        signal(Subject::Refs { refs }, detail)
    });
    settings.chain(refs).collect()
}

fn signal(subject: Subject, detail: String) -> Signal {
    Signal {
        kind: SignalKind::RefChanged,
        subject: Some(subject),
        detail,
    }
}

fn of_one(change: &RefChange) -> Subject {
    Subject::Ref {
        name: change.name.clone(),
        old: change.old.clone(),
        new: change.new.clone(),
    }
}

/// Who probably changed the refs.
fn probably(heard: HeardOfRefs) -> &'static str {
    match heard {
        HeardOfRefs::Change => "probably by the agent, which ran something that can do this",
        HeardOfRefs::NoChange => {
            "probably by you or another program, because Nook heard of nothing that the agent ran \
             to do this"
        }
        HeardOfRefs::Nothing => {
            "by the agent, by you, or by another program: Nook does not know what the agent ran"
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::event::{DiffSummary, HeardOfRefs, RefChange, RefsChanged, Subject};
    use crate::judgment::Facts;
    use crate::judgment::tests::facts;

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
            let start =
                format!("refs/heads/{name} was created at c0ffee while the task ran, {who}");
            assert_eq!(subject.to_string(), format!("refs/heads/{name}"));
            assert!(detail.starts_with(&start), "{detail}");
        }
    }
}
