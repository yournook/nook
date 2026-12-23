//! The task has the same files as its base commit.

use super::Facts;
use crate::event::{Signal, SignalKind};

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    if !facts.changes.files.is_empty() {
        return Vec::new();
    }
    vec![Signal {
        kind: SignalKind::NothingChanged,
        subject: None,
        detail: format!(
            "nothing changed compared to the base commit {}",
            facts.changes.base_commit
        ),
    }]
}

#[cfg(test)]
mod tests {
    use super::super::tests::facts;
    use super::detect;
    use crate::event::{DiffSummary, FileChange, Signal, SignalKind};

    #[test]
    fn only_a_task_without_a_changed_file_has_changed_nothing() {
        let mut changes = DiffSummary {
            base_commit: "ba5e".to_owned(),
            files: Vec::new(),
        };
        let expected = Signal {
            kind: SignalKind::NothingChanged,
            subject: None,
            detail: "nothing changed compared to the base commit ba5e".to_owned(),
        };
        assert_eq!(facts(&changes, detect), [expected]);

        // A changed file mode changes no line.
        changes.files.push(FileChange {
            path: "run.sh".to_owned(),
            is_new: false,
            added: Some(0),
            deleted: Some(0),
        });
        assert_eq!(facts(&changes, detect), []);
    }
}
