//! Other branches or tags, or shared Git settings, changed while the task ran.
//!
//! Nook cannot tell for certain whether the agent or a person changed a ref, so all of them are
//! one signal that says what probably happened. If what was heard of the agents of several runs
//! differs, there is one for each. What is known to be from elsewhere is not here, see
//! [`refs`](crate::run::refs). A setting is here only if it changed in an earlier run, because the
//! run itself ends in an Error.

use std::collections::{BTreeMap, BTreeSet};

use nook_protocol::event::{HeardOfRefs, RefChange, Signal, SignalKind, Subject};

use super::Facts;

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
            "probably by you or another program, because nook heard of nothing that the agent ran \
             to do this"
        }
        HeardOfRefs::Nothing => {
            "by the agent, by you, or by another program: nook does not know what the agent ran"
        }
    }
}

#[cfg(test)]
mod tests;
