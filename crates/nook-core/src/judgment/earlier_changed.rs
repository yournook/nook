//! An earlier task whose changes the task started from has another commit now.
//!
//! What the task did can rest on something that is not so anymore, and no gate of the task
//! shows that, because they ran with the old changes.

use super::Facts;
use crate::event::{Signal, SignalKind};

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    let changed = { facts.started_from.iter() }.filter(|earlier| earlier.has_changed());
    changed
        .map(|earlier| Signal {
            kind: SignalKind::EarlierTaskChanged,
            subject: None,
            detail: earlier.change(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::tests::facts;
    use super::detect;
    use crate::earlier::Earlier;
    use crate::event::{DiffSummary, SignalKind};
    use crate::judgment::Facts;
    use crate::task::TaskId;

    #[test]
    fn every_earlier_task_with_another_commit_is_a_signal_that_names_both() {
        let earlier = |id, had: Option<&str>, now: Option<&str>| Earlier {
            task: TaskId::new(id).unwrap(),
            had: had.map(str::to_owned),
            now: now.map(str::to_owned),
            is_merged: false,
        };
        let started_from = [
            earlier(1, Some("c1c1c1c1c1"), Some("c2c2c2c2c2")),
            earlier(2, Some("c3"), Some("c3")),
            earlier(3, Some("c4"), None),
        ];
        let changes = DiffSummary {
            base_commit: "ba5e".to_owned(),
            files: Vec::new(),
        };
        let found = facts(&changes, |facts| {
            detect(&Facts {
                started_from: &started_from,
                ..*facts
            })
        });

        let found: Vec<_> = { found.iter() }
            .map(|signal| (signal.kind, signal.detail.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                (
                    SignalKind::EarlierTaskChanged,
                    "task 1 has commit c2c2c2c2 now, and this one has its commit c1c1c1c1"
                ),
                (
                    SignalKind::EarlierTaskChanged,
                    "task 3 has no changes now, and this one has its commit c4"
                ),
            ]
        );
    }
}
