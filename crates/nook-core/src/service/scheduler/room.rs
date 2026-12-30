//! Starting a task only while the machine has room for it, see [`crate::system::room`].
//!
//! What the machine lacks is one more thing that holds back the queued tasks, see
//! [`crate::records::hold`]. It is measured each time something could start, so nothing about it is
//! recorded, and a restarted daemon finds it out by itself.
//!
//! Nothing tells Nook that there is room again. So [`Scheduler::wait_for_room`] looks again from
//! time to time, but only while a task waits for it. If the disk with the worktrees is short, it
//! first makes room: it removes what tasks left behind, and then build output that nobody uses.

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use tokio::sync::watch;
use tokio::task::spawn_blocking;
use tokio::time::{Instant, sleep};

use super::{Running, Scheduler};
use crate::Error;
use crate::records::config::{Config, load_project};
use crate::records::hold::Hold;
use crate::records::store::EventStore;
use crate::records::task::TaskId;
use crate::repository::project::{Project, ProjectName};
use crate::system::room::{Place, Room, ShortDisk};

/// After this time, Nook tries again to make room although no task has ended meanwhile. A person can
/// have closed a program that kept something in use.
const MAKE_ROOM_AGAIN: Duration = Duration::from_mins(10);

/// The projects in which something waits only for room, and what the machine lacks for them.
#[derive(Debug, Clone, Default)]
pub(crate) struct Held {
    /// Those with queued tasks that wait.
    queued: BTreeMap<ProjectName, Hold>,
    /// Those with a task that Nook wants to update before it pushes it. Such a task is not queued.
    updates: BTreeMap<ProjectName, Hold>,
}

impl Held {
    /// What the queued tasks of `project` wait for.
    pub(crate) fn of_queued(&self, project: &ProjectName) -> Option<&Hold> {
        self.queued.get(project)
    }

    fn is_empty(&self) -> bool {
        self.queued.is_empty() && self.updates.is_empty()
    }

    fn all(&self) -> impl Iterator<Item = (&ProjectName, &Hold)> {
        self.queued.iter().chain(&self.updates)
    }
}

/// What the machine lacks for a task of one project.
pub(super) struct Short {
    disk: Option<Hold>,
    /// The room, if memory is short.
    memory: Option<Room>,
}

impl Short {
    /// What holds back the next task. Without space on the disk, it would fail for sure. For memory
    /// it waits only if something of Nook works that may give some back, because memory that others
    /// use may never come back.
    pub(super) fn hold(&self) -> Option<Hold> {
        let memory = self.memory.as_ref().filter(|room| room.is_at_work());
        { self.disk.clone() }.or_else(|| memory.map(|_| Hold::Memory))
    }

    /// The hold for the disk, which a person who starts a conversation is told of.
    pub(super) fn disk(&self) -> Option<&Hold> {
        self.disk.as_ref()
    }
}

/// Whether Nook has files on one of the disks that are short, which it may be able to remove.
fn has_files_of_nook(hold: &Hold) -> bool {
    let is_of_nook = |disk: &ShortDisk| disk.place != Place::Repository;
    matches!(hold, Hold::Disk { disks, .. } if disks.iter().any(is_of_nook))
}

impl Scheduler {
    /// Finds out what the machine lacks for a task of `project`. That can take a moment, so it must
    /// be called where it may block, and before `running` is locked.
    pub(super) fn measure(&self, project: &Project, config: &Config) -> Short {
        let room = self.0.supervisor.room();
        let min = config.min_free_disk;
        let disks = room.short_disks(&self.0.nook, project, min);
        let is_memory_short = config.wait_for_memory && room.is_memory_short();
        Short {
            disk: (!disks.is_empty()).then_some(Hold::Disk {
                disks,
                min,
                can_reclaim: !config.reclaim.is_empty(),
            }),
            memory: is_memory_short.then(|| room.clone()),
        }
    }

    /// The projects that wait for room, for a client that shows why.
    pub(crate) fn held(&self) -> watch::Receiver<Held> {
        self.0.held.subscribe()
    }

    /// Remembers what the machine lacks for the queued tasks of `project`, or that they do not wait
    /// for room.
    pub(super) fn note_held(&self, project: &ProjectName, hold: Option<Hold>) {
        self.0.held.send_if_modified(|held| {
            if held.queued.get(project) == hold.as_ref() {
                return false;
            }
            match hold {
                Some(hold) => held.queued.insert(project.clone(), hold),
                None => held.queued.remove(project),
            };
            true
        });
    }

    /// Refuses to run the task `id` of `project` again if there is no room for it. This is asked
    /// before anything is made for the run, because that would need room too, each time that it is
    /// tried. If something else holds the task back as well, that is the reason, as for a task that
    /// waits.
    pub(super) fn ensure_room(
        &self,
        project: &Project,
        config: &Config,
        store: &EventStore,
        id: TaskId,
    ) -> Result<(), Error> {
        let short = self.measure(project, config);
        if short.hold().is_none() {
            return Ok(());
        }
        let running = self.running();
        let running = running.as_ref().ok_or_else(Error::daemon_stopping)?;
        let free = store.ensure_free(&running.limits(config, &short), id);
        free.inspect_err(|error| self.note_refused(&project.name, error))
    }

    /// Remembers that Nook could not update a task of `project` before a push because of `hold`.
    /// If that is a lack of room, [`Scheduler::wait_for_room`] tells when it is over. The end of a
    /// run or a decision tells the rest.
    pub(super) fn note_refused_update(&self, project: &ProjectName, hold: Hold) {
        if hold.is_no_room() {
            self.0.held.send_modify(|held| {
                held.updates.insert(project.clone(), hold);
            });
        }
    }

    /// Lets Nook push again in each project where an update was refused and there is room now, and
    /// forgets those where nothing is left to push. Must be called where it may block.
    fn look_at_updates(&self) {
        let refused: Vec<_> = self.0.held.borrow().updates.keys().cloned().collect();
        for project in refused {
            // Without settings, the push finds out what is wrong, and tells the user.
            let hold = load_project(&self.0.nook, &project)
                .ok()
                .and_then(|(registered, loaded)| self.measure(&registered, &loaded.config).hold());
            if let Some(hold) = hold {
                let left = self.tasks_to_push_of(&project);
                if left.map_or(true, |tasks| !tasks.is_empty()) {
                    self.note_refused_update(&project, hold);
                    continue;
                }
            }
            self.0.held.send_modify(|held| {
                held.updates.remove(&project);
            });
            self.0.to_push.notify_one();
        }
    }

    /// Makes room soon after the checks of a task of `project` were refused with `error` because
    /// there is too little.
    pub(super) fn note_refused(&self, project: &ProjectName, error: &Error) {
        if let Error::HeldBack { hold } = error
            && hold.is_no_room()
        {
            self.note_held(project, Some(hold.clone()));
        }
    }

    /// Forgets the projects that wait for room no more, except those in `looked_at`, for which that
    /// is known. The caller has locked `running`, so nobody asks for a task meanwhile.
    pub(super) fn forget_held(&self, _: &Running, looked_at: &[ProjectName]) {
        let held = self.0.held.borrow().queued.clone();
        for project in held.keys().filter(|name| !looked_at.contains(name)) {
            // While its settings cannot be read, or the store fails, for example on the full disk,
            // its tasks still wait, and nothing else would look at them again.
            let queued = self.open_store(project).and_then(|it| it.has_queued());
            if !queued.unwrap_or(true) {
                self.note_held(project, None);
            }
        }
    }

    /// While a task waits for room, makes some if it can, and starts the queued tasks and the
    /// updates before a push each time `interval` has passed. Never returns.
    pub(crate) async fn wait_for_room(self, interval: Duration) {
        let mut held = self.held();
        // The end of a task may leave something to remove.
        let mut ended = self.0.ended.subscribe();
        let mut last_try: Option<Instant> = None;
        loop {
            let can_help = { held.wait_for(|held| !held.is_empty()).await }
                .expect("the scheduler keeps the sender")
                .all()
                .any(|(_, hold)| has_files_of_nook(hold));
            let is_due = ended.has_changed().unwrap_or(false)
                || last_try.is_none_or(|last| last.elapsed() >= MAKE_ROOM_AGAIN);
            if can_help && is_due {
                ended.mark_unchanged();
                last_try = Some(Instant::now());
                let this = self.clone();
                // A panic is already reported by the panic hook.
                let _ = spawn_blocking(move || this.make_room()).await;
            } else {
                sleep(interval).await;
            }
            self.start_queued().await;
            let this = self.clone();
            let _ = spawn_blocking(move || this.look_at_updates()).await;
        }
    }

    /// Removes what nobody needs until the disk with the worktrees has enough room for the projects
    /// that wait. Must be called where it may block, with a Tokio runtime.
    fn make_room(&self) {
        self.remove_left_behind();
        let held = self.0.held.borrow().clone();
        let held: BTreeSet<_> = held.all().map(|(project, _)| project).collect();
        // Read once, because it is asked before each task whose output could go.
        let held: Vec<_> = { held.iter() }
            .filter_map(|project| load_project(&self.0.nook, project).ok())
            .map(|(project, loaded)| (project, loaded.config.min_free_disk))
            .collect();
        let room = self.0.supervisor.room();
        let lacks_space = |(project, min): &(Project, u64)| {
            let short = room.short_disks(&self.0.nook, project, *min);
            short.iter().any(|disk| disk.place == Place::Worktrees)
        };
        self.reclaim_until(|| !held.iter().any(lacks_space));
    }
}
