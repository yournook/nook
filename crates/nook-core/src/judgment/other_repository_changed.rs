//! The clone of another project that an agent could read is not as it was before, or Nook does not
//! know that, and nobody has decided about the task since.
//!
//! An agent only reads there. But a person can have worked in their clone meanwhile, so it is for
//! them to say whose change it is.

use super::Facts;
use crate::event::{Signal, SignalKind, Subject};

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    { facts.others_changed.iter() }
        .map(|(run, repo)| Signal {
            kind: SignalKind::OtherRepositoryChanged,
            subject: Some(Subject::Repository(repo.in_short(*run))),
            detail: repo.describe(*run),
        })
        .collect()
}

#[cfg(test)]
mod tests;
