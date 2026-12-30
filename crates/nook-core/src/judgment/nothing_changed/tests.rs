use nook_protocol::event::{DiffSummary, FileChange, Signal, SignalKind};

use super::super::tests::facts;
use super::detect;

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
