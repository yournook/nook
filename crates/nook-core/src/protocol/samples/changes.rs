//! The examples of the messages of `changes`.

use crate::changes::protocol::{ShowChanges, ShownChanges};
use crate::changes::{Change, ChangesSoFar, Content, FileSoFar};
use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};
use crate::task::TaskId;

/// One file of every kind.
fn sample_changes() -> ChangesSoFar {
    let file = |path: &str, change, content| FileSoFar {
        path: path.to_owned(),
        change,
        content,
    };
    let lines = Content::Lines {
        added: 1,
        deleted: 0,
        patch: b"@@ -0,0 +1 @@\n+hello\n".to_vec(),
    };
    ChangesSoFar {
        files: vec![
            file("a.txt", Change::Added, lines),
            file("b.png", Change::Deleted, Content::Binary),
            file(
                "big",
                Change::Modified,
                Content::TooLarge { bytes: 1 << 30 },
            ),
            file("other/", Change::Added, Content::Repository),
            file("secret", Change::Added, Content::Unreadable),
        ],
        total: 6,
    }
}

pub(crate) fn all() -> Samples {
    Samples {
        requests: vec![Request::ShowChanges(ShowChanges {
            project: "app".parse().unwrap(),
            task: TaskId::new(7).unwrap(),
            known: Some(4),
        })],
        responses: vec![
            Response::Changes(ShownChanges {
                computation: 4,
                changes: None,
            }),
            Response::Changes(ShownChanges {
                computation: 5,
                changes: Some(sample_changes()),
            }),
        ],
        ..Samples::default()
    }
}
