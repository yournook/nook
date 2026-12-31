//! A client can also follow the events of a project. Every event store that the
//! scheduler opens signals the channel of its project after each commit, and a
//! [`Subscription`] reads what is new from the store when that happens. The
//! scheduler keeps nothing for it.

use std::num::NonZeroUsize;

use super::Scheduler;
use crate::Error;
use crate::records::config::{Config, load_project};
use crate::records::store::EventStore;
use crate::repository::project::{ProjectName, Registry};
use crate::service::subscription::Subscription;
use crate::system::error::describe;

impl Scheduler {
    /// Follows the events of `project`: the returned [`Subscription`] gives
    /// the current tasks first, or with `after` only the events recorded after
    /// the event with that sequence number, and then every later event in
    /// order, without a gap or a duplicate.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, if `after` is past the last event, which means
    /// that the client followed another event store, and if the event store cannot be
    /// read.
    pub async fn subscribe(
        &self,
        project: ProjectName,
        after: Option<u64>,
    ) -> Result<Subscription, Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        // Taken before anything is read, so that no event is missed between
        // what the subscription reads and the signal that wakes it.
        let recorded = self.0.stores.subscribe(&project);
        if let Some(seq) = after {
            let last = self.with_store(&project, EventStore::last_seq).await?;
            if seq > last {
                return Err(Error::other(format!(
                    "cannot continue after event {seq}: the last event of the project is {last}, \
                     so the event store is not the one that the client followed"
                )));
            }
        }
        Ok(Subscription::new(self.clone(), project, recorded, after))
    }

    /// The limit of active tasks of `project`, as configured now, or `None` if it cannot be read.
    pub(crate) async fn max_parallel(&self, project: &ProjectName) -> Option<NonZeroUsize> {
        { self.config_of(project).await }.map(|config| config.max_parallel)
    }

    /// The settings of `project` as they are now, or `None` if they cannot be read.
    pub(super) async fn config_of(&self, project: &ProjectName) -> Option<Config> {
        let name = project.clone();
        let loaded = { self.blocking(move |this| load_project(&this.0.nook, &name)) }.await;
        match loaded {
            Ok((_, loaded)) => Some(loaded.config),
            Err(error) => {
                tracing::debug!(
                    project = project.as_str(),
                    error = describe(&error),
                    "could not read the settings of the project"
                );
                None
            }
        }
    }
}

#[cfg(test)]
mod tests;
