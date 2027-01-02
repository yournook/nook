use super::Origin;
use crate::by_hand::CommitBy;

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
        (commit(CommitBy::Person), "you made commit ba5eba1"),
        (
            commit(CommitBy::Unknown),
            "nook cannot tell who made commit ba5eba1",
        ),
        (files(0), "nook cannot tell who changed a, src/b"),
        (
            files(1),
            "nook cannot tell who changed a, src/b and 1 more file",
        ),
        (
            files(2),
            "nook cannot tell who changed a, src/b and 2 more files",
        ),
        (
            unseen,
            "nook could not look whether somebody changed its files: no answer",
        ),
        (
            Origin::Unwatched,
            "an agent ran before nook looked whether somebody changed its files",
        ),
    ] {
        assert_eq!(origin.describe(), expected);
    }
}
