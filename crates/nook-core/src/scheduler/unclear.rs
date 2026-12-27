//! Projects of which nobody can tell whether they have tasks, for example while the disk is away
//! that the link of the project leads to. [`NookDir::has_database`](crate::paths::NookDir) says
//! which links count.
//!
//! What works in the background leaves such a project alone. What a person asks for is refused with
//! the reason, because [`Stores::open`](crate::store::Stores::open) fails.

use std::sync::PoisonError;

use super::Scheduler;
use crate::error::describe;
use crate::project::ProjectName;

impl Scheduler {
    /// Whether `project` has a database, for a round over the projects in the background. `None` if
    /// nobody can tell. The log says why, once for all rounds until that changes.
    ///
    /// Starts the queued tasks if this is the first look that can tell again, because what would
    /// have started them meanwhile left the project out. Must be called where it may block, with
    /// a Tokio runtime if there are any, and not while `running` is locked.
    pub(super) fn look_for_database(&self, project: &ProjectName) -> Option<bool> {
        let (found, is_clear_again) = self.note_database(project);
        if is_clear_again {
            self.start_queued_of_now(project);
        }
        found
    }

    /// As [`look_for_database`](Self::look_for_database), but only returns whether this is the
    /// first look that can tell again. For the one that starts the queued tasks itself.
    pub(super) fn note_database(&self, project: &ProjectName) -> (Option<bool>, bool) {
        let found = self.0.nook.has_database(project);
        let mut unclear = self
            .0
            .unclear
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match found {
            Ok(has_database) => (Some(has_database), unclear.remove(project).is_some()),
            Err(error) => {
                let why = describe(&error);
                if unclear.insert(project.clone(), why.clone()).as_ref() != Some(&why) {
                    tracing::warn!(
                        %project,
                        error = why,
                        "nothing is done for the project in the background"
                    );
                }
                (None, false)
            }
        }
    }
}

#[cfg(test)]
mod tests;
