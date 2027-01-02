use super::Origin;
use crate::by_hand::CommitBy;
use crate::pull_request::Why;

/// docs/security-model.md#the-lead-of-a-project-or-a-group
#[test]
fn a_person_reads_what_is_in_a_task_before_they_let_nook_merge_it() {
    let commit = |by| Origin::Commit {
        hash: "ba5eba11ba5e".to_owned(),
        by,
    };
    let files = |more| Origin::Files {
        names: ["a", "src/b"].map(str::to_owned).into(),
        more,
    };
    let in_gates = Origin::InGates {
        names: ["a", "src/b"].map(str::to_owned).into(),
        more: 0,
        is_interrupted: true,
    };
    let unseen = Origin::Unseen {
        why: "no answer".to_owned(),
    };
    for (origin, expected) in [
        (
            Origin::Unknown,
            "an earlier nook did not record who started it",
        ),
        (Origin::Issue, "its text is from an issue"),
        (Origin::Lead, "a lead started it or wrote something for it"),
        (commit(CommitBy::Person), "you made a commit (ba5eba11ba5e)"),
        (
            commit(CommitBy::Unknown),
            "nook cannot tell who made a commit (ba5eba11ba5e)",
        ),
        (
            files(0),
            "nook cannot tell who changed its files (a, src/b)",
        ),
        (
            files(1),
            "nook cannot tell who changed its files (a, src/b and 1 more)",
        ),
        (
            in_gates,
            "files changed after a gate was interrupted (a, src/b)",
        ),
        (
            unseen,
            "nook could not look whether somebody changed its files (no answer)",
        ),
        (
            Origin::Unwatched,
            "an agent ran before nook looked whether somebody changed its files",
        ),
    ] {
        assert_eq!(Why::from(&origin).to_string(), expected);
    }
}
