//! Whether the machine has room for one more task or gate: free space on the disks, and memory.
//!
//! A task on a full disk fails for reasons that have nothing to do with it, so a queued task waits
//! until each disk that it writes to has `min_free_disk` free, see [`crate::hold`]. While memory is
//! short, no task and no gate starts. What runs already goes on.
//!
//! Memory that Nook does not use may never come back. So nothing waits for it if nothing else of
//! Nook works. For that, a [`Room`] counts the tasks and trials that work, without those that wait
//! themselves: for the turn of an exclusive gate, for the start of a stopped project, for memory,
//! or in a conversation, whose agent can wait for its user for days. Space on a disk is waited for
//! also if nothing else runs, because without it the task would fail for sure.
//!
//! What cannot be measured counts as enough, and the log says so once.

#[cfg(not(target_os = "linux"))]
mod macos;
#[cfg(any(target_os = "linux", test))]
mod memory;
pub(crate) mod size;

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

#[cfg(target_os = "linux")]
use rustix::fs::{StatVfs, statvfs as stat};
use tokio::sync::watch;
use tokio::task::spawn_blocking;
use tokio::time::sleep;

#[cfg(not(target_os = "linux"))]
use self::macos::{free_of, is_short, stat};
#[cfg(target_os = "linux")]
use self::memory::is_short;
use crate::Error;
use crate::error::describe;
use crate::exclusive;
use crate::paths::NookDir;
use crate::project::Project;
use crate::supervisor::Supervisor;

/// How long until something that waits for room looks again. Nothing tells that there is some.
pub(crate) const LOOK_AGAIN: Duration = Duration::from_secs(10);

/// What tells how much room there is. It is called where it may block.
pub(crate) trait Measure: fmt::Debug + Send + Sync {
    /// The disk with the file or directory `path`.
    fn disk(&self, path: &Path) -> io::Result<Disk>;

    fn is_memory_short(&self) -> Result<bool, Error>;
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Disk {
    /// The same for every path on it.
    pub(crate) id: u64,
    /// How many bytes a normal user can still write.
    pub(crate) free: u64,
}

/// This machine.
#[derive(Debug)]
pub(crate) struct Machine {
    /// What is before the paths of the files of the system, which only Linux has.
    root: PathBuf,
}

impl Default for Machine {
    fn default() -> Self {
        Self { root: "/".into() }
    }
}

impl Measure for Machine {
    fn disk(&self, path: &Path) -> io::Result<Disk> {
        Ok(Disk {
            id: fs::metadata(path)?.dev(),
            free: free_of(&stat(path)?),
        })
    }

    fn is_memory_short(&self) -> Result<bool, Error> {
        is_short(&self.root)
    }
}

/// How many bytes a normal user can still write.
#[cfg(target_os = "linux")]
fn free_of(stat: &StatVfs) -> u64 {
    stat.f_bavail.saturating_mul(stat.f_frsize)
}

/// What a file says instead of the machine, for the tests of the program: the free bytes of the
/// only disk, and then `short` if memory is. Without the file, there is room.
#[derive(Debug)]
pub(crate) struct Told(pub(crate) PathBuf);

impl Told {
    fn read(&self) -> String {
        fs::read_to_string(&self.0).unwrap_or_default()
    }
}

impl Measure for Told {
    fn disk(&self, _: &Path) -> io::Result<Disk> {
        let text = self.read();
        let free = text.split_whitespace().next();
        let free = free.and_then(|free| free.parse().ok()).unwrap_or(u64::MAX);
        Ok(Disk { id: 0, free })
    }

    fn is_memory_short(&self) -> Result<bool, Error> {
        Ok(self.read().split_whitespace().nth(1) == Some("short"))
    }
}

/// What a task writes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Worktrees,
    /// The directory for the temporary files of the tasks.
    Temporary,
    /// The Git directory of the repository, which grows with every commit.
    Repository,
}

/// A disk with less free space than there has to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortDisk {
    /// What a person knows on it, such as `~/.nook`.
    pub name: String,
    pub free: u64,
    /// The first [`Place`] on it.
    pub place: Place,
}

/// The room of the machine, and how much of Nook works in it. Clones share the same one.
///
/// It measures nothing, and there is always room, until [`Room::measure_with`] says how. So the
/// tests do not depend on the machine that they run on.
#[derive(Debug, Clone, Default)]
pub(crate) struct Room(Arc<Inner>);

#[derive(Debug, Default)]
struct Inner {
    measure: OnceLock<Box<dyn Measure>>,
    /// How many tasks and trials work. It can be below 0 if something rests that was never
    /// counted, as in a test of a gate alone.
    at_work: watch::Sender<isize>,
    /// What the log has said that it cannot be measured.
    logged: Mutex<BTreeSet<String>>,
}

/// Counts for the tasks and trials that work, or against them while one rests, until it is
/// dropped.
#[derive(Debug)]
pub(crate) struct Work {
    room: Room,
    by: isize,
}

impl Work {
    /// Ends the rest if nothing else works, and returns whether it did. Of two that rest, only one
    /// can.
    fn goes_on_alone(&mut self) -> bool {
        let is_alone = { &self.room.0.at_work }.send_if_modified(|at_work| {
            let is_alone = *at_work < 1;
            if is_alone {
                *at_work += 1;
            }
            is_alone
        });
        if is_alone {
            self.by = 0;
        }
        is_alone
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        self.room.0.at_work.send_modify(|count| *count -= self.by);
    }
}

impl Room {
    /// Measures with `measure` from now on. Only the first call counts.
    pub(crate) fn measure_with(&self, measure: impl Measure + 'static) {
        let _ = self.0.measure.set(Box::new(measure));
    }

    /// Counts a task or a trial that works.
    pub(crate) fn work(&self) -> Work {
        self.count(1)
    }

    /// Does not count a task or a trial that is at work while it only waits.
    pub(crate) fn rest(&self) -> Work {
        self.count(-1)
    }

    fn count(&self, by: isize) -> Work {
        self.0.at_work.send_modify(|count| *count += by);
        let room = self.clone();
        Work { room, by }
    }

    pub(crate) fn is_at_work(&self) -> bool {
        *self.0.at_work.borrow() > 0
    }

    /// Whether memory is short. It must be called where it may block.
    pub(crate) fn is_memory_short(&self) -> bool {
        let Some(measure) = self.0.measure.get() else {
            return false;
        };
        measure.is_memory_short().unwrap_or_else(|error| {
            self.log_once("the memory", &error);
            false
        })
    }

    /// The disks that a task of `project` writes to and that have less than `min` bytes free, each
    /// once.
    pub(crate) fn short_disks(
        &self,
        nook: &NookDir,
        project: &Project,
        min: u64,
    ) -> Vec<ShortDisk> {
        let disk_of_nook = self.disk(nook.root()).map(|disk| disk.id);
        let places = [
            (Place::Worktrees, nook.worktrees(&project.name)),
            (Place::Temporary, nook.tmp()),
            (Place::Repository, project.git_dir.clone()),
        ];
        let mut seen = Vec::new();
        let mut short = Vec::new();
        for (place, path) in places {
            let Some(disk) = self.disk(&path).filter(|disk| !seen.contains(&disk.id)) else {
                continue;
            };
            seen.push(disk.id);
            if disk.free >= min {
                continue;
            }
            let known = if Some(disk.id) == disk_of_nook {
                nook.root()
            } else if path.ends_with(".git") {
                path.parent().unwrap_or(&path)
            } else {
                &path
            };
            short.push(ShortDisk {
                name: in_home(known, std::env::home_dir().as_deref()),
                free: disk.free,
                place,
            });
        }
        short
    }

    /// The disk that `path` is on, or will be once it is made.
    fn disk(&self, path: &Path) -> Option<Disk> {
        let measure = self.0.measure.get()?;
        // One that cannot be looked up cannot be measured either, and what is above it can.
        let is_found = |path: &&Path| path.try_exists().unwrap_or(false);
        let nearest = path.ancestors().find(is_found)?;
        let disk = measure.disk(nearest).map_err(|error| {
            let what = format!("the disk of {}", path.display());
            let error = Error::failed(format!("could not read {}", nearest.display()), error);
            self.log_once(&what, &error);
        });
        disk.ok()
    }

    fn log_once(&self, what: &str, error: &Error) {
        let logged = self.0.logged.lock();
        let mut logged = logged.unwrap_or_else(PoisonError::into_inner);
        if logged.insert(what.to_owned()) {
            let error = describe(error);
            tracing::warn!(error, "could not measure {what}, so nothing waits for it");
        }
    }
}

/// `path` as a person writes it, with `~` for their home.
fn in_home(path: &Path, home: Option<&Path>) -> String {
    let within = home.and_then(|home| path.strip_prefix(home).ok());
    within.map_or_else(
        || path.display().to_string(),
        |within| format!("~/{}", within.display()),
    )
}

/// Waits while memory is short and something else of Nook works. `tell` is called once if so, and
/// `step` is what starts then.
///
/// An exclusive gate gives back its `turn` meanwhile. One that runs before an agent ends does not
/// wait for memory, and the agent would lose its time while it waits for a gate that does. Returns
/// whether it gave the turn back, so that it has to wait for one again.
///
/// # Errors
///
/// Fails if `cancel` completes or the daemon stops meanwhile, and as `tell` does.
pub(crate) async fn wait_for_memory(
    supervisor: &Supervisor,
    step: impl Fn() -> String,
    mut cancel: Pin<&mut impl Future<Output = ()>>,
    turn: &mut Option<exclusive::Place>,
    tell: impl FnOnce() -> Result<(), Error>,
) -> Result<bool, Error> {
    let room = supervisor.room();
    let had_turn = turn.is_some();
    let mut tell = Some(tell);
    let mut resting = None;
    let mut at_work = room.0.at_work.subscribe();
    loop {
        let measured = room.clone();
        let is_short = spawn_blocking(move || measured.is_memory_short()).await;
        // A panic is already reported by the panic hook.
        if !is_short.unwrap_or(false) || resting.get_or_insert_with(|| room.rest()).goes_on_alone()
        {
            return Ok(had_turn && turn.is_none());
        }
        if let Some(tell) = tell.take() {
            tell()?;
            *turn = None;
        }
        tokio::select! {
            biased;
            () = cancel.as_mut() => return Err(Error::Interrupted { step: step() }),
            () = supervisor.stopping() => return Err(Error::daemon_stopping()),
            () = async { drop(at_work.wait_for(|count| *count < 1).await) } => {}
            () = sleep(LOOK_AGAIN) => {}
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
