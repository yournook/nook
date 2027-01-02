//! Every event store that the scheduler opens signals the channel of its project after each commit,
//! and a [`Subscription`] then reads what is new from the store.

use std::num::NonZeroUsize;

use super::Scheduler;
use crate::Error;
use crate::records::config::{Config, home_settings, load_project};
use crate::records::store::EventStore;
use crate::repository::project::{ProjectName, Registry};
use crate::service::subscription::Subscription;
use crate::system::error::describe;

impl Scheduler {
    /// The [`Subscription`] gives the current tasks first, or with `after` only the events after
    /// that sequence number, and then every later event in order, without a gap or a duplicate.
    pub async fn subscribe(
        &self,
        project: ProjectName,
        after: Option<u64>,
    ) -> Result<Subscription, Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        // This is before anything is read, so that no event is missed between that and the signal.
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

    pub(crate) async fn max_parallel(&self, project: &ProjectName) -> Option<NonZeroUsize> {
        { self.config_of(project).await }.map(|config| config.max_parallel)
    }

    /// What keeps the daemon from taking a setting of `~/.nook/nook.toml`.
    pub(crate) async fn mistake_in_settings(&self) -> Option<String> {
        let read = { self.blocking(|this| home_settings(&this.0.nook)) }.await;
        read.err().map(|error| describe(&error))
    }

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
