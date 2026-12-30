use std::path::Path;

use nook_core::records::next_start::StartReport;
use nook_core::records::task::TaskState;
use nook_core::run::worktree::Outcome;

use super::clean_summary;
use crate::status::tests::ended;

#[test]
fn a_clean_of_a_merged_task_says_that_it_was_closed_and_what_is_gone() {
    let reason = "pull request 7 was merged";
    let task = ended(TaskState::Merged, reason, StartReport::default());
    let text = |branch_deleted| {
        let outcome = Outcome::Merged { branch_deleted };
        clean_summary(&task, Path::new("/w/nook-1"), &outcome)
    };

    let kept =
        "closed task 1 as merged: pull request 7 was merged\nthe worktree /w/nook-1 is gone\n";
    assert_eq!(text(false), kept);
    let deleted = format!("{kept}deleted the branch nook/1, which was merged\n");
    assert_eq!(text(true), deleted);
}
