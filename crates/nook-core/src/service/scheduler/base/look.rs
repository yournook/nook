//! Whether the base branch of a project has changed here, for everyone who follows the project.
//!
//! Nobody tells nook of a `git pull`, so it looks again and again. All clients of a project share
//! one look, which goes on as long as there is one of them, and starts no Git if nothing changed.

use std::collections::HashMap;
use std::sync::{MutexGuard, PoisonError};
use std::time::Duration;

use nook_protocol::base::BaseStatus;
use tokio::sync::watch;
use tokio::time::sleep;

use crate::repository::project::ProjectName;
use crate::service::scheduler::Scheduler;

const PAUSE: Duration = Duration::from_secs(2);

/// As long as the branch cannot be read, every look can start Git, so the pause doubles up to this.
const LONGEST: Duration = Duration::from_mins(1);

/// `None` until nook has looked. Inside is what it found, or `None` if it could not read that.
type Seen = Option<Option<BaseStatus>>;

/// An entry is there as long as somebody looks for the project.
pub(crate) type Looks = HashMap<ProjectName, watch::Sender<Seen>>;

/// What one client knows of it.
#[derive(Debug)]
pub(crate) struct Look(watch::Receiver<Seen>);

impl Look {
    /// From then on, [`changed`](Self::changed) waits for something else.
    pub(crate) async fn now(&mut self) -> Option<BaseStatus> {
        let seen = self.0.wait_for(Option::is_some).await;
        seen.ok()?.clone().flatten()
    }

    pub(crate) async fn changed(&mut self) -> Result<(), watch::error::RecvError> {
        self.0.changed().await
    }
}

impl Scheduler {
    fn base_looks(&self) -> MutexGuard<'_, Looks> {
        self.0
            .base_looks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn look_at_base(&self, project: &ProjectName) -> Look {
        let mut looks = self.base_looks();
        if let Some(tell) = looks.get(project) {
            return Look(tell.subscribe());
        }
        let (tell, look) = watch::channel(None);
        looks.insert(project.clone(), tell.clone());
        tokio::spawn(
            self.clone()
                .look_until_nobody_follows(project.clone(), tell),
        );
        Look(look)
    }

    async fn look_until_nobody_follows(self, project: ProjectName, tell: watch::Sender<Seen>) {
        let mut changes = self.0.base_changed.subscribe();
        let mut pause = PAUSE;
        loop {
            let status = self.base_status(&project).await;
            pause = pause_after(pause, status.is_some());
            tell.send_if_modified(|seen| {
                let is_new = seen.as_ref() != Some(&status);
                *seen = Some(status);
                is_new
            });
            tokio::select! {
                () = sleep(pause) => {}
                told = changes.changed() => told.expect("the scheduler keeps the sender"),
                () = tell.closed() => {
                    // Under the lock, so that nobody joins a look that ends.
                    let mut looks = self.base_looks();
                    if tell.receiver_count() == 0 {
                        looks.remove(&project);
                        return;
                    }
                }
            }
        }
    }
}

fn pause_after(last: Duration, could_read: bool) -> Duration {
    if could_read {
        PAUSE
    } else {
        (last * 2).min(LONGEST)
    }
}

#[cfg(test)]
mod tests;
