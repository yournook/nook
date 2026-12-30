//! The tests of a changed file could not be read.

use nook_protocol::event::{Signal, SignalKind, Subject};

use super::Facts;

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    let mut signals = Vec::new();
    for file in facts.rust_files.iter().chain(facts.other_files) {
        for (tests, commit) in [
            (&file.before, "the base commit"),
            (&file.after, "the commit of the task"),
        ] {
            if let Err(reason) = tests {
                signals.push(Signal {
                    kind: SignalKind::TestsNotCompared,
                    subject: Some(Subject::File {
                        path: file.path.clone(),
                        line: None,
                    }),
                    detail: format!(
                        "the tests in {} were not compared, because in {commit} {reason}",
                        file.path
                    ),
                });
            }
        }
    }
    signals
}
