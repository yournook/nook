//! What the system did not say in the time that a daemon has for its start.
//!
//! A client waits for that start, so it cannot take longer. But a system that is only slow, such as a Mac
//! on which many programs start, says it a moment later. So the same daemon looks again, at once and then
//! [`PAUSE`] after each look, for [`FOR`] at most. After a signal, it does not even
//! [wait](Group::cannot_wait) for that. It sends no signal without the [proof](super::groups) that a
//! signal always needs. If there is nothing of the kind, nothing is asked.
//!
//! **A task that was active stays so until then.** Nothing is recorded for it, neither what may still run
//! nor how it ended. So once the system has answered, it [becomes](super::left) what it would have become
//! at the start, and if this daemon is killed too, the next one finds the same as this one did. If nobody
//! can say it after all that time, a person has to look, as after an answer that proves nothing.
//!
//! **What is no active task,** a teardown and a trial, is recorded at the start as something that may
//! still run, because its temporary files can go at any moment. Here it is only stopped once it is proven.
//!
//! This does not take what was recorded without a start for the task, which [never](super::groups)
//! happens. It asks the same question about the same group again: the ID, the start of the leader, and the
//! file are those that the step recorded, and what was found in the group before proves nothing. If the ID
//! was given out again meanwhile, the start of the leader tells.

use std::cell::Cell;
use std::path::PathBuf;
use std::time::Duration;

use tokio::time::{Instant, sleep};

use super::groups::{self, Group};
use super::settle;
use crate::Error;
use crate::environment::Environment;
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::reach::compare::LIMIT_IF_STOPPED;
use crate::start_time::ToStop;
use crate::store::EventStore;
use crate::task::{Task, TaskId};

/// For how long it is looked again.
const FOR: Duration = Duration::from_mins(5);

/// How long is waited after a look before the next one.
const PAUSE: Duration = Duration::from_secs(5);

/// What nobody could say yet.
#[derive(Debug, Default)]
pub(crate) struct Unsaid {
    /// The tasks that are still as the earlier daemon left them.
    pub(super) tasks: Vec<OpenTask>,
    /// The groups that are of no active task. It is recorded already that they may run.
    pub(super) others: Vec<Group>,
}

/// An active task of an earlier daemon of which a process may still run, as far as anybody can say.
#[derive(Debug)]
pub(crate) struct OpenTask {
    pub(crate) project: ProjectName,
    /// The Git directory of its repository.
    pub(crate) git_dir: PathBuf,
    pub(crate) task: Task,
    pub(super) groups: Vec<Group>,
}

impl Unsaid {
    /// Adds `group`, which is of no active task, if it `is_open`. One that can be mistaken for a later
    /// one is left out: the task can run a step again before the next look.
    pub(super) fn add_if_unmistakable(&mut self, group: Group, is_open: impl Fn(&Group) -> bool) {
        if group.is_unmistakable() && is_open(&group) {
            self.others.push(group);
        }
    }

    pub(crate) fn tasks(&self) -> impl Iterator<Item = &OpenTask> {
        self.tasks.iter()
    }

    /// The tasks as they are, without another look.
    #[cfg(test)]
    pub(crate) fn into_tasks(self) -> Vec<OpenTask> {
        self.tasks
    }

    /// Looks again until everything is said or the time is over, and stops what is proven. `settle` gets
    /// each task as soon as all of its groups are said, or once it `is_given_up`, or at the end. The
    /// groups of one that is given up are still looked at then, like those of no active task.
    pub(crate) async fn look_again(
        self,
        is_given_up: impl Fn(&ProjectName, TaskId) -> bool,
        settle: impl FnMut(OpenTask),
    ) {
        let look = async |groups: Vec<&mut Group>| groups::stop(groups, true, each_look()).await;
        self.look_again_with(look, is_given_up, settle).await;
    }

    /// Does what [`look_again`](Self::look_again) says, with this way to `look` at the groups.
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
            // All that a task still has, because one of which everything was said can end meanwhile.
            let of_tasks = self.tasks.iter_mut().flat_map(|open| &mut open.groups);
            let groups = of_tasks.chain(&mut self.others);
            look(groups.filter(|group| group.may_run()).collect()).await;
            let is_over = Instant::now() >= end;
            for open in std::mem::take(&mut self.tasks) {
                let waits = open.groups.iter().any(Group::is_open) && !is_over;
                if waits && !is_given_up(&open.project, open.task.id) {
                    self.tasks.push(open);
                } else {
                    // A person did not wait for the answer, and what runs has to end all the same.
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

/// How long one look and the signals after it may take. No client waits for that, so a slow answer gets
/// more time than at the start.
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
    /// How many groups it has, for [`record_left`](Self::record_left).
    pub(crate) fn groups(&self) -> usize {
        self.groups.len()
    }

    /// Records what may still run of the group with this `number`. That has to come before the task ends,
    /// so that the next daemon does it again if this one is killed.
    ///
    /// # Errors
    ///
    /// Fails if the store does.
    pub(crate) fn record_left(&self, number: usize, store: &mut EventStore) -> Result<(), Error> {
        self.groups[number].record(store)
    }

    /// Records what becomes of the task, as [`left`](super::left) says, and returns it as it is then. If
    /// it is still Verifying, its checks are to run again.
    ///
    /// The daemon serves its clients by now, and a person can pull. So the remote is asked with
    /// `environment` whether a branch that moved was only pulled, as after each step. That can take a
    /// while, so no lock may be held.
    ///
    /// # Errors
    ///
    /// Fails if that cannot be recorded. The task is as it was then, and this can be done again.
    pub(crate) fn settle(
        &self,
        nook: &NookDir,
        store: &mut EventStore,
        environment: &Environment,
    ) -> Result<Task, Error> {
        // Its own, because nobody waits for the start of the daemon anymore.
        let patience = Cell::new(LIMIT_IF_STOPPED);
        settle(nook, self, store, &patience, Some(environment))
    }
}

#[cfg(test)]
mod tests;
