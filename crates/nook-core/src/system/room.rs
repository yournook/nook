//! Whether the machine has room for one more task or gate: free space on the disks, and memory.
//! What cannot be measured counts as enough.
//!
//! A task on a full disk fails for reasons that have nothing to do with it, so a queued task waits
//! until each disk that it writes to has `min_free_disk` free, see [`crate::records::hold`].
//!
//! Memory that nook does not use may never come back, so nothing waits for it if nothing else of
//! nook works. For that, a [`Room`] counts the tasks that work, without those that wait themselves,
//! such as for the turn of an exclusive gate or in a conversation.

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
use crate::system::error::describe;
use crate::system::exclusive;
use crate::system::paths::NookDir;
use crate::system::supervisor::Supervisor;
use nook_protocol::project::Project;
pub use nook_protocol::room::*;

#[cfg(not(target_os = "linux"))]
mod macos;
#[cfg(any(target_os = "linux", test))]
mod memory;

/// Nothing tells that there is room again, so whoever waits looks again after this.
pub(crate) const LOOK_AGAIN: Duration = Duration::from_secs(10);

pub(crate) trait Measure: fmt::Debug + Send + Sync {
    fn disk(&self, path: &Path) -> io::Result<Disk>;

    fn is_memory_short(&self) -> Result<bool, Error>;
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Disk {
    pub(crate) id: u64,
    /// Bytes that a normal user can still write.
    pub(crate) free: u64,
}

#[derive(Debug)]
pub(crate) struct Machine {
    /// Comes before the paths of what the system says about itself.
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

#[cfg(target_os = "linux")]
fn free_of(stat: &StatVfs) -> u64 {
    stat.f_bavail.saturating_mul(stat.f_frsize)
}

/// For the tests of the program: a file with the free bytes of the only disk, and then `short` if
/// memory is. Without the file, there is room.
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

/// Clones share the same room. There is always room until [`Room::measure_with`] says how to
/// measure, so the tests do not depend on the machine that they run on.
#[derive(Debug, Clone, Default)]
pub(crate) struct Room(Arc<Inner>);

#[derive(Debug, Default)]
struct Inner {
    measure: OnceLock<Box<dyn Measure>>,
    /// Can be below 0 if something rests that was never counted, as in a test of a gate alone.
    at_work: watch::Sender<isize>,
    logged: Mutex<BTreeSet<String>>,
}

#[derive(Debug)]
pub(crate) struct Work {
    room: Room,
    by: isize,
}

impl Work {
    /// Ends the rest if nothing else works. Of two that rest, only one can.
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
    pub(crate) fn measure_with(&self, measure: impl Measure + 'static) {
        let _ = self.0.measure.set(Box::new(measure));
    }

    pub(crate) fn work(&self) -> Work {
        self.count(1)
    }

    /// Does not count a task that is at work while it only waits.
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

    pub(crate) fn is_memory_short(&self) -> bool {
        let Some(measure) = self.0.measure.get() else {
            return false;
        };
        measure.is_memory_short().unwrap_or_else(|error| {
            self.log_once("the memory", &error);
            false
        })
    }

    /// Each disk once that a task of `project` writes to and that has less than `min` bytes free.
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

    /// `None` if nobody can tell.
    pub(crate) fn disk(&self, path: &Path) -> Option<Disk> {
        let measure = self.0.measure.get()?;
        // A path that cannot be looked up cannot be measured, but what is above it can.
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

pub(crate) fn in_home(path: &Path, home: Option<&Path>) -> String {
    let within = home.and_then(|home| path.strip_prefix(home).ok());
    within.map_or_else(
        || path.display().to_string(),
        |within| format!("~/{}", within.display()),
    )
}

/// Waits while memory is short and something else of nook works. `tell` is called once if so, and
/// `step` is what starts then.
///
/// An exclusive gate gives back its `turn` meanwhile, because a gate that runs before an agent ends
/// does not wait for memory, and the agent would lose its time. Returns whether the turn was given
/// back.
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
