//! What the worktrees of a project take on the disk, as a client gets it.
//!
//! The daemon measures, see `scheduler/disk.rs`. A number is as old as it says, and nothing makes a
//! newer one because somebody asks. These types are part of the wire format of [`crate::protocol`],
//! and `nook status --json` prints them. `docs/status-json/disk.md` describes that.

use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::event::unix_millis;
use crate::room::size;

/// What the worktree of one task takes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskUse {
    pub bytes: u64,
    /// Whether that is what it takes. If not, something could not be read or changed meanwhile, so
    /// it can be more, and less if something was removed.
    pub is_complete: bool,
    /// How much of it Nook can remove at most before the worktree goes. The files can be clones of
    /// others, and then much less comes free. `None` if Nook could not find out.
    pub reclaimable_bytes: Option<u64>,
    #[serde(rename = "measured_at_ms", with = "unix_millis")]
    pub measured_at: SystemTime,
}

impl DiskUse {
    /// Such as `6.1 GB, up to 5.8 GB can go`.
    #[must_use]
    pub fn describe(&self) -> String {
        let can_go = match self.reclaimable_bytes {
            None => "not known how much can go".to_owned(),
            Some(0) => "nothing to reclaim".to_owned(),
            Some(bytes) => up_to(bytes),
        };
        let how_sure = if self.is_complete {
            ""
        } else {
            " counted but not complete"
        };
        format!("{}{how_sure}, {can_go}", size::show(self.bytes))
    }
}

/// What the worktrees of all tasks of a project take, also of those that are closed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectDiskUse {
    /// How many worktrees there are.
    pub worktrees: usize,
    /// For how many of them the size is missing or not complete.
    pub incomplete: usize,
    /// The sum of the sizes that are known. A file that several worktrees have counts once.
    pub bytes: u64,
    /// The sum of what is known, as in [`DiskUse::reclaimable_bytes`].
    pub reclaimable_bytes: u64,
    /// For how many of the others Nook could not find out how much it can remove.
    pub reclaimable_unknown: usize,
    /// When the oldest of the numbers was measured, or `None` if there is none yet.
    #[serde(rename = "oldest_measured_at_ms", with = "unix_millis::optional")]
    pub oldest_measured_at: Option<SystemTime>,
}

impl ProjectDiskUse {
    /// Adds one worktree, with what is known about it.
    pub(crate) fn add(&mut self, known: Option<&DiskUse>) {
        self.worktrees += 1;
        let complete = known.filter(|known| known.is_complete);
        self.incomplete += usize::from(complete.is_none());
        let is_unknown = complete.is_some_and(|known| known.reclaimable_bytes.is_none());
        self.reclaimable_unknown += usize::from(is_unknown);
        if let Some(known) = known {
            self.bytes += known.bytes;
            self.reclaimable_bytes += known.reclaimable_bytes.unwrap_or_default();
            let oldest = self.oldest_measured_at.unwrap_or(known.measured_at);
            self.oldest_measured_at = Some(oldest.min(known.measured_at));
        }
    }

    /// Such as `41 GB in 8 worktrees, up to 38 GB can go, 1 not fully measured`.
    #[must_use]
    pub fn describe(&self) -> String {
        let count = match self.worktrees {
            0 => return "no worktrees".to_owned(),
            1 => "1 worktree".to_owned(),
            more => format!("{more} worktrees"),
        };
        if self.oldest_measured_at.is_none() {
            return format!("{count}, not measured yet");
        }
        let mut parts = vec![format!("{} in {count}", size::show(self.bytes))];
        if self.reclaimable_bytes > 0 {
            parts.push(up_to(self.reclaimable_bytes));
        }
        if self.reclaimable_unknown > 0 {
            let unknown = self.reclaimable_unknown;
            parts.push(format!("not known how much can go in {unknown}"));
        }
        if self.incomplete > 0 {
            parts.push(format!("{} not fully measured", self.incomplete));
        }
        parts.join(", ")
    }
}

fn up_to(bytes: u64) -> String {
    format!("up to {} can go", size::show(bytes))
}

#[cfg(test)]
pub(crate) mod samples {
    use std::time::{Duration, UNIX_EPOCH};

    use super::{DiskUse, ProjectDiskUse};

    pub(crate) fn sample_disk_use() -> DiskUse {
        DiskUse {
            bytes: 6_100_000_000,
            is_complete: true,
            reclaimable_bytes: Some(5_800_000_000),
            measured_at: UNIX_EPOCH + Duration::from_millis(1_700_000_000_123),
        }
    }

    pub(crate) fn sample_project_disk_use() -> ProjectDiskUse {
        let mut project = ProjectDiskUse::default();
        project.add(Some(&sample_disk_use()));
        project.add(None);
        project
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::samples::{sample_disk_use, sample_project_disk_use};
    use super::{DiskUse, ProjectDiskUse};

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
}
