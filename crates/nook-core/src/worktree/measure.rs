//! How much a worktree takes on the disk.
//!
//! What counts is the blocks of the files, not their length. A file with several names counts once.
//! No link is followed, and another file system that is mounted in the worktree is not entered.
//!
//! Anybody can change the worktree meanwhile, and what moves from a directory that was not read yet
//! to one that was is never seen. So at the end, each directory has to be as it was when it was
//! read. If one is not, or cannot be read, the sum says that it is not complete.
//!
//! Some file systems, such as ZFS, give a new file its blocks only some seconds after it was
//! written. So the sum is not complete either if a file has [fewer than it may get](is_early).

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::ffi::{CStr, OsStr};
use std::mem::take;
use std::ops::ControlFlow;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustix::fs::{AtFlags, FileType, Mode, Stat, fstat, lstat, open, statat};

use super::walk::{Seen, walk};
use crate::delete::NO_LINK;

/// How long it works before it rests, see [`Pace`].
pub(crate) const BURST: Duration = Duration::from_millis(5);

/// How long the path of a directory in the worktree can be. No system looks up a longer one at the
/// end, and those of a deep chain would take a lot of memory.
const LONGEST_PATH: usize = 4096;

/// The number of the top directory of each subvolume of Btrfs. One in the worktree looks like
/// another file system but belongs to the worktree. It is not entered, and the sum says so.
const SUBVOLUME: u64 = 256;

/// How many times as long as it has worked it rests.
const REST: u32 = 4;

const LONGEST_REST: Duration = Duration::from_secs(1);

/// How long after its last change every file has its blocks. ZFS writes them every 5 seconds, and
/// later on a disk that is busy.
pub(crate) const SETTLED: Duration = Duration::from_mins(1);

/// How many bytes some files take, and whether those are all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sum {
    pub(crate) bytes: u64,
    pub(crate) is_complete: bool,
}

const NOTHING: Sum = Sum {
    bytes: 0,
    is_complete: true,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Measured {
    /// The worktree with everything in it.
    pub(crate) all: Sum,
    /// What would go with the directories that have output. A file with another name outside of them
    /// would stay, so it is not in here.
    pub(crate) output: Sum,
    /// Whether a file is [early](is_early), so that another measure is worth it once [`SETTLED`]
    /// has passed.
    pub(crate) is_early: bool,
    pub(crate) shared: Shared,
}

/// The files that have a name outside of the worktree too, so that another worktree can have them.
/// Some package managers link the files of a store into each project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Shared {
    pub(crate) device: i128,
    /// The number and the bytes of each.
    pub(crate) files: Vec<(u64, u64)>,
}

/// Lets work go on for a `burst` and then rest, so that it takes about a fifth of the time of
/// one core and of the disk. After each burst, it goes on only if `go_on` says so.
///
/// macOS and Linux have no common way to give one thread a low priority, and that of the process
/// would count for the agents too.
pub(crate) struct Pace<'a> {
    burst: Duration,
    since: Instant,
    go_on: &'a mut dyn FnMut() -> bool,
    /// Whether `go_on` has said no, which holds from then on.
    is_over: bool,
}

impl<'a> Pace<'a> {
    pub(crate) fn new(burst: Duration, go_on: &'a mut dyn FnMut() -> bool) -> Self {
        Self {
            burst,
            since: Instant::now(),
            go_on,
            is_over: false,
        }
    }

    /// To be called before each piece of work.
    pub(super) fn step(&mut self) -> ControlFlow<()> {
        let worked = self.since.elapsed();
        let has_time = !self.burst.saturating_sub(worked).is_zero();
        if has_time && !self.is_over {
            return ControlFlow::Continue(());
        }
        self.ask()?;
        sleep(rest_after(worked));
        self.since = Instant::now();
        ControlFlow::Continue(())
    }

    fn ask(&mut self) -> ControlFlow<()> {
        self.is_over = self.is_over || !(self.go_on)();
        if self.is_over {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    }
}

fn rest_after(worked: Duration) -> Duration {
    worked.saturating_mul(REST).min(LONGEST_REST)
}

/// What changes if an entry of a directory comes or goes, or if another directory takes its place.
fn stamp(stat: &Stat) -> (u64, i128, i128) {
    let nanoseconds = i128::from(stat.st_mtime_nsec);
    (stat.st_ino, i128::from(stat.st_mtime), nanoseconds)
}

fn bytes_of(stat: &Stat) -> u64 {
    // A block has this size here, whatever the disk has.
    u64::try_from(stat.st_blocks).unwrap_or_default() * 512
}

/// Whether a file with this `length` may still get more than its `bytes` on the disk, because it
/// `changed` only just before `now`. Both are since 1970. It can also have a hole or be compressed,
/// and nothing tells that apart until [`SETTLED`] has passed.
fn is_early(length: u64, bytes: u64, changed: Duration, now: Duration) -> bool {
    // It is 0 for a change in the future: the clock was set back, or the file changed meanwhile.
    bytes < length && now.saturating_sub(changed) < SETTLED
}

/// [`is_early`] for what `stat` is about. A link has its length without any block.
fn is_early_file(stat: &Stat, now: Duration) -> bool {
    let length = u64::try_from(stat.st_size).unwrap_or_default();
    // The time of the content is often that of an archive or of a copied file.
    let changed = u64::try_from(i128::from(stat.st_ctime)).unwrap_or_default();
    let changed = Duration::from_secs(changed);
    FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile
        && is_early(length, bytes_of(stat), changed, now)
}

/// A directory that is read.
struct Folder {
    /// Relative to the worktree.
    path: PathBuf,
    stamp: (u64, i128, i128),
    is_output: bool,
}

/// A file with several names.
struct Linked {
    bytes: u64,
    is_early: bool,
    names: u128,
    /// How many of them were met.
    seen: u128,
    /// How many of them are in directories with output.
    in_output: u128,
}

struct Tally<'a> {
    outputs: &'a [PathBuf],
    /// When this began, since 1970.
    now: Duration,
    device: i128,
    folders: Vec<Folder>,
    /// By device and number.
    linked: HashMap<(i128, u64), Linked>,
    measured: Measured,
}

impl<'a> Tally<'a> {
    /// With only the worktree itself, which is at place 0 of `folders`.
    fn new(root: &Stat, outputs: &'a [PathBuf]) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let mut tally = Self {
            outputs,
            now: now.unwrap_or_default(),
            device: i128::from(root.st_dev),
            folders: Vec::new(),
            linked: HashMap::new(),
            measured: Measured {
                all: NOTHING,
                output: NOTHING,
                is_early: false,
                shared: Shared {
                    device: i128::from(root.st_dev),
                    files: Vec::new(),
                },
            },
        };
        tally.add_folder(PathBuf::new(), root, false);
        tally
    }

    /// Returns its place in `folders`.
    fn add_folder(&mut self, path: PathBuf, stat: &Stat, is_output: bool) -> usize {
        self.add(bytes_of(stat), is_output);
        self.folders.push(Folder {
            path,
            stamp: stamp(stat),
            is_output,
        });
        self.folders.len() - 1
    }

    fn add(&mut self, bytes: u64, is_output: bool) {
        self.measured.all.bytes += bytes;
        if is_output {
            self.measured.output.bytes += bytes;
        }
    }

    /// Adds a file, of which more may come if it `is_early`.
    fn add_file(&mut self, bytes: u64, is_early: bool, is_output: bool) {
        self.add(bytes, is_output);
        if is_early {
            self.measured.is_early = true;
            self.miss(is_output);
        }
    }

    fn miss(&mut self, is_output: bool) {
        self.measured.all.is_complete = false;
        if is_output {
            self.measured.output.is_complete = false;
        }
    }

    /// Counts the directory `name` in the one at the place `of`. Returns its place, unless it is on
    /// another file system or too deep.
    fn look_at_folder(&mut self, of: usize, name: &CStr, stat: &Stat) -> Option<usize> {
        let folder = &self.folders[of];
        if i128::from(stat.st_dev) != self.device {
            if stat.st_ino == SUBVOLUME {
                self.miss(folder.is_output);
            }
            return None;
        }
        let path = folder.path.join(OsStr::from_bytes(name.to_bytes()));
        if path.as_os_str().len() > LONGEST_PATH {
            self.miss(folder.is_output);
            return None;
        }
        let is_output = folder.is_output || self.outputs.contains(&path);
        Some(self.add_folder(path, stat, is_output))
    }

    /// Counts what was met in the directory at the place `of`. Returns the place of a directory
    /// that is to be read.
    fn look(&mut self, of: usize, seen: &Seen<'_>) -> Option<usize> {
        let is_output = self.folders[of].is_output;
        let Seen::Entry { parent, name } = seen else {
            self.miss(is_output);
            return None;
        };
        let Ok(stat) = statat(parent, *name, AtFlags::SYMLINK_NOFOLLOW) else {
            self.miss(is_output);
            return None;
        };
        if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
            return self.look_at_folder(of, name, &stat);
        }
        let is_early = is_early_file(&stat, self.now);
        let names = u128::from(stat.st_nlink);
        if names == 1 {
            self.add_file(bytes_of(&stat), is_early, is_output);
            return None;
        }
        let file = (i128::from(stat.st_dev), stat.st_ino);
        let linked = self.linked.entry(file).or_insert(Linked {
            bytes: bytes_of(&stat),
            is_early,
            names,
            seen: 0,
            in_output: 0,
        });
        linked.seen += 1;
        linked.in_output += u128::from(is_output);
        None
    }
}

/// Measures `worktree`, and in it the directories `outputs`, whose paths are relative to it.
/// Returns `None` if `pace` ends it, which is also asked at the end, or if the worktree cannot be
/// opened.
pub(crate) fn measure(
    worktree: &Path,
    outputs: &[PathBuf],
    pace: &mut Pace<'_>,
) -> Option<Measured> {
    let root = open(worktree, NO_LINK, Mode::empty()).ok()?;
    let mut tally = Tally::new(&fstat(&root).ok()?, outputs);
    let walked = walk(&root, 0, &mut |of, seen| {
        pace.step()?;
        ControlFlow::Continue(tally.look(of, &seen))
    });
    if walked.is_break() {
        return None;
    }
    for ((device, file), linked) in take(&mut tally.linked) {
        let is_output = linked.in_output == linked.names;
        tally.add_file(linked.bytes, linked.is_early, is_output);
        if linked.seen < linked.names && device == tally.device {
            tally.measured.shared.files.push((file, linked.bytes));
        }
    }
    for folder in take(&mut tally.folders) {
        if pace.step().is_break() {
            return None;
        }
        let now = lstat(worktree.join(&folder.path));
        if !now.is_ok_and(|now| stamp(&now) == folder.stamp) {
            tally.miss(folder.is_output);
        }
    }
    pace.ask().is_continue().then_some(tally.measured)
}
