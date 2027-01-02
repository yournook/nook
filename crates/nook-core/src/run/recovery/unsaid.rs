//! A client waits for the start of the daemon, so it cannot take longer. But a slow system says it
//! a moment later. So the same daemon looks again, at once and then [`PAUSE`] after each look, for
//! [`FOR`] at most. After a signal, it does not even [wait](Group::cannot_wait) for that. It sends
//! no signal without the [proof](super::groups) that a signal always needs.
//!
//! An active task stays so until then, and nothing is recorded for it. So it [becomes](super::left)
//! what it would have become at the start, and if this daemon is killed too, the next one finds the
//! same.
//!
//! A teardown is recorded at the start as something that may still run, because its temporary files
//! can go at any moment.

use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

use tokio::time::{Instant, sleep};

use super::groups::{self, Group};
use super::settle;
use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId};
use crate::repository::project::ProjectName;
use crate::run::tokens::Uncounted;
use crate::system::environment::Environment;
use crate::system::paths::NookDir;
use crate::system::start_time::ToStop;

const FOR: Duration = Duration::from_mins(5);

const PAUSE: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
pub(crate) struct Unsaid {
    pub(super) tasks: Vec<OpenTask>,
    /// Those of no active task, and the programs of leads and in terminals. It is recorded already
    /// that they may run. A lead starts again only once its earlier program is over.
    pub(super) others: Vec<Group>,
}

/// A process of it may still run, as far as anybody can say.
#[derive(Debug)]
pub(crate) struct OpenTask {
    pub(crate) project: ProjectName,
    /// The Git directory of its repository.
    pub(crate) git_dir: PathBuf,
    pub(crate) task: Task,
    pub(super) groups: Vec<Group>,
}

impl Unsaid {
    /// A group that can be mistaken for a later one is left out: the task can run a step again
    /// before the next look.
    pub(super) fn add_if_unmistakable(&mut self, group: Group, is_open: impl Fn(&Group) -> bool) {
        if group.is_unmistakable() && is_open(&group) {
            self.others.push(group);
        }
    }

    pub(crate) fn tasks(&self) -> impl Iterator<Item = &OpenTask> {
        self.tasks.iter()
    }

    #[cfg(test)]
    pub(crate) fn into_tasks(self) -> Vec<OpenTask> {
        self.tasks
    }

    /// Stops what is proven. `settle` gets each task as soon as all of its groups are said, or once
    /// it `is_given_up`, or at the end. The groups of one that is given up are still looked at
    /// then.
    pub(crate) async fn look_again(
        self,
        is_given_up: impl Fn(&ProjectName, TaskId) -> bool,
        settle: impl FnMut(OpenTask),
    ) {
        let look = async |groups: Vec<&mut Group>| groups::stop(groups, true, each_look()).await;
        self.look_again_with(look, is_given_up, settle).await;
    }

    async fn look_again_with(
        mut self,
        look: impl AsyncFn(Vec<&mut Group>),
        is_given_up: impl Fn(&ProjectName, TaskId) -> bool,
        mut settle: impl FnMut(OpenTask),
    ) {
        let end = Instant::now() + FOR;
        let mut looks = 0;
        while !(self.tasks.is_empty() && self.others.is_empty()) {
            let of_tasks = self.tasks.iter().flat_map(|open| &open.groups);
            let cannot_wait = of_tasks.chain(&self.others).any(Group::cannot_wait);
            if looks > 0 && !cannot_wait {
                sleep(PAUSE).await;
            }
            looks += 1;
            // A group of which everything was said can end meanwhile.
            let of_tasks = self.tasks.iter_mut().flat_map(|open| &mut open.groups);
            let groups = of_tasks.chain(&mut self.others);
            look(groups.filter(|group| group.may_run()).collect()).await;
            let is_over = Instant::now() >= end;
            for open in std::mem::take(&mut self.tasks) {
                let waits = open.groups.iter().any(Group::is_open) && !is_over;
                if waits && !is_given_up(&open.project, open.task.id) {
                    self.tasks.push(open);
                } else {
                    // What still runs of a task that is given up has to end all the same.
                    for group in &open.groups {
                        self.add_if_unmistakable(group.clone(), Group::is_open);
                    }
                    settle(open);
                }
            }
            self.others.retain(|group| group.is_open() && !is_over);
        }
        tracing::info!(looks, "looked again at what an earlier daemon left");
    }
}

/// No client waits for this look, so it gets more time.
fn each_look() -> ToStop {
    let now = Instant::now();
    let after = |seconds| now + Duration::from_secs(seconds);
    ToStop {
        ask: after(10),
        kill: after(15),
        end: after(20),
    }
}

impl OpenTask {
    /// A number for each process group that is to be recorded.
    pub(crate) fn groups(&self) -> Range<usize> {
        0..self.groups.len()
    }

    /// Has to come before the task ends, so that the next daemon does it again if this one is
    /// killed.
    pub(crate) fn record_left(&self, number: usize, store: &mut EventStore) -> Result<(), Error> {
        self.groups[number].record(store)
    }

    /// If the returned task is still Verifying, its checks are to run again. If this fails, the
    /// task is as it was, and this can be done again. Returns also what its agent used if nobody
    /// has read that.
    ///
    /// The remote is asked with `environment` whether a branch that moved was only pulled. That can
    /// take a while, so no lock may be held.
    pub(crate) fn settle(
        &self,
        nook: &NookDir,
        store: &mut EventStore,
        environment: &Environment,
    ) -> Result<(Task, Option<Uncounted>), Error> {
        settle(nook, self, store, Some(environment))
    }
}

#[cfg(test)]
mod tests;
