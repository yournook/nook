//! Projects of which nobody can tell whether they have tasks, for example while the disk is away
//! that the link of the project leads to. [`NookDir::has_database`](crate::system::paths::NookDir)
//! says which links count.
//!
//! What works in the background leaves such a project alone. What a person asks for is refused with
//! the reason, because [`Stores::open`](crate::records::store::Stores::open) fails.

use std::sync::PoisonError;

use super::Scheduler;
use crate::repository::project::ProjectName;
use crate::system::error::describe;
use crate::system::paths::has_database;

impl Scheduler {
    /// Whether `project` has a database, for a round over the projects in the background. `None` if
    /// nobody can tell. The log says why, once for all rounds until that changes.
    ///
    /// Only looks: some rounds do so on a thread that may hang and has no Tokio runtime.
    pub(super) fn look_for_database(&self, project: &ProjectName) -> Option<bool> {
        let found = has_database(&self.0.nook, project);
        let mut unclear = self
            .0
            .unclear
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match found {
            Ok(has_database) => {
                unclear.remove(project);
                Some(has_database)
            }
            Err(error) => {
                let why = describe(&error);
                if unclear.insert(project.clone(), why.clone()).as_ref() != Some(&why) {
                    tracing::warn!(
                        %project,
                        error = why,
                        "nothing is done for the project in the background"
                    );
                }
                None
            }
        }
    }
}

#[cfg(test)]
mod tests;
