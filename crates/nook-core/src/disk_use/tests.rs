use std::time::Duration;

use super::samples::{sample_disk_use, sample_project_disk_use, sample_worktrees_disk};
use super::{DiskUse, ProjectDiskUse, TaskDisk};
use crate::task::TaskId;

#[test]
fn what_is_told_about_the_worktrees_is_found_by_task() {
    let told = sample_worktrees_disk();
    let of = |id| told.of(TaskId::new(id).unwrap());
    assert_eq!(of(7), told.tasks[0]);
    assert_eq!(of(7).disk, Some(sample_disk_use()));
    assert_eq!(of(9), TaskDisk::unknown(TaskId::new(9).unwrap()));
}

#[test]
fn a_worktree_says_how_much_it_takes_and_how_sure_that_is() {
    let known = sample_disk_use();
    assert_eq!(known.describe(), "6.1 GB, up to 5.8 GB can go");
    let nothing = DiskUse {
        reclaimable_bytes: Some(0),
        ..known.clone()
    };
    assert_eq!(nothing.describe(), "6.1 GB, nothing to reclaim");
    let partly = DiskUse {
        is_complete: false,
        reclaimable_bytes: None,
        ..known
    };
    let says = "6.1 GB counted but not complete, not known how much can go";
    assert_eq!(partly.describe(), says);
}

#[test]
fn a_project_adds_up_what_is_known_and_counts_what_is_not() {
    let mut project = ProjectDiskUse::default();
    assert_eq!(project.describe(), "no worktrees");
    project.add(None);
    assert_eq!(project.describe(), "1 worktree, not measured yet");

    let known = sample_disk_use();
    let mut project = ProjectDiskUse::default();
    project.add(Some(&known));
    let says = "6.1 GB in 1 worktree, up to 5.8 GB can go";
    assert_eq!(project.describe(), says);
    let older = DiskUse {
        bytes: 1_000_000_000,
        reclaimable_bytes: Some(200_000_000),
        measured_at: known.measured_at - Duration::from_secs(9),
        ..known.clone()
    };
    project.add(Some(&older));
    let says = "7.1 GB in 2 worktrees, up to 6 GB can go";
    assert_eq!(project.describe(), says);
    assert_eq!(project.oldest_measured_at, Some(older.measured_at));

    // Each of these has something that nobody knows.
    let partly = DiskUse {
        is_complete: false,
        ..older.clone()
    };
    let unknown = DiskUse {
        reclaimable_bytes: None,
        measured_at: known.measured_at,
        ..older.clone()
    };
    let neither = DiskUse {
        is_complete: false,
        ..unknown.clone()
    };
    for (add, says) in [
        (
            Some(&unknown),
            "8.1 GB in 3 worktrees, up to 6 GB can go, not known how much can go in 1",
        ),
        (
            Some(&partly),
            "9.1 GB in 4 worktrees, up to 6.2 GB can go, not known how much can go in 1, \
             1 not fully measured",
        ),
        (
            None,
            "9.1 GB in 5 worktrees, up to 6.2 GB can go, not known how much can go in 1, \
             2 not fully measured",
        ),
        (
            Some(&neither),
            "10.1 GB in 6 worktrees, up to 6.2 GB can go, not known how much can go in 1, \
             3 not fully measured",
        ),
    ] {
        project.add(add);
        assert_eq!(project.describe(), says);
    }
    assert_eq!(project.oldest_measured_at, Some(older.measured_at));
}

#[test]
fn a_project_without_output_does_not_offer_any() {
    let mut project = ProjectDiskUse::default();
    project.add(Some(&DiskUse {
        reclaimable_bytes: Some(0),
        ..sample_disk_use()
    }));
    assert_eq!(project.describe(), "6.1 GB in 1 worktree");
    assert_eq!(sample_project_disk_use().incomplete, 1);
}
