//! A client can also follow the events of a project. Every event store that the
//! scheduler opens signals one channel after each commit, and a
//! [`Subscription`] reads what is new from the store when that happens. The
//! scheduler keeps nothing for it.

use std::num::NonZeroUsize;

use tokio::task::spawn_blocking;

use super::Scheduler;
use crate::Error;
use crate::config::load_project;
use crate::error::describe;
use crate::project::{ProjectName, Registry};
use crate::store::EventStore;
use crate::subscription::Subscription;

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
    ///
    /// # Panics
    ///
    /// Panics if reading the event store panics.
    pub async fn subscribe(
        &self,
        project: ProjectName,
        after: Option<u64>,
    ) -> Result<Subscription, Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        // Taken before anything is read, so that no event is missed between
        // what the subscription reads and the signal that wakes it.
        let recorded = self.0.recorded.subscribe();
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
        let (nook, name) = (self.0.nook.clone(), project.clone());
        let loaded = spawn_blocking(move || load_project(&nook, &name))
            .await
            .expect("loading the configuration does not panic");
        match loaded {
            Ok((_, loaded)) => Some(loaded.config.max_parallel),
            Err(error) => {
                tracing::debug!(
                    project = project.as_str(),
                    error = describe(&error),
                    "could not read max_parallel"
                );
                None
            }
        }
    }
}
