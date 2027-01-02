//! Moving the base branch here to what GitHub has.
//!
//! It only moves forward, and Git keeps what the person did: it refuses if one of their files is in
//! the way, and nothing has changed then. Two settings could break that, so they are overridden:
//! `merge.autoStash` would stash their changes and can leave a conflict, and by default Git
//! replaces an ignored file, such as a `.env`, without a word. Their hooks run, as with `git pull`.
//! If Git cannot finish, nook puts back what Git [had changed already](before).

mod before;
mod index;
mod raw;
mod touched;

use std::fs::{self, File, TryLockError};
use std::io;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use nook_protocol::base::{Unfinished, WhyNotUpdated};
use nook_protocol::text::{one_line, plain, shell_word};

use rustix::process::{Pid, Signal, kill_process_group};
use tokio::runtime::Handle;
use tokio::time::timeout;

use self::before::{Before, Dir};
use crate::Error;
use crate::records::task::Task;
use crate::repository::branch::resolve_branch;
use crate::repository::git::{Hooks, PROTOCOLS, git, git_with_remote};
use crate::run::worktree::worktrees_on;
use crate::system::environment::Environment;
use crate::system::files::{canonical, file_error, remove_dir};
use crate::system::private;
use crate::system::room::{Room, in_home};
use crate::system::spawn::spawn;

/// For the hooks, and for filters that fetch a file, as those of Git LFS.
pub(crate) const LIMIT: Duration = Duration::from_mins(10);

/// So long, Git can clean up after it was told to stop.
const GRACE: Duration = Duration::from_secs(10);

/// What the update works with.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Update<'a> {
    pub(crate) repo: &'a Path,
    pub(crate) tasks: &'a [Task],
    pub(crate) environment: &'a Environment,
    /// For the updates of this project alone. It is there only while one runs, or as long as
    /// something is [left](left) of one.
    pub(crate) dir: &'a Path,
    pub(crate) room: &'a Room,
    pub(crate) limit: Duration,
}

/// How a Git with the hooks of the person has ended.
struct Ended {
    said: String,
    is_too_late: bool,
    was_killed: bool,
}

/// What became of an earlier update.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Earlier {
    /// Nothing is left of it.
    Done,
    /// It is that of a daemon that was killed.
    StillRuns,
    Left(Unfinished),
}

impl Earlier {
    /// No update can begin then.
    pub(crate) fn why(self) -> Option<WhyNotUpdated> {
        match self {
            Self::Done => None,
            Self::StillRuns => Some(WhyNotUpdated::StillRuns),
            Self::Left(left) => Some(WhyNotUpdated::Unfinished { said: None, left }),
        }
    }
}

/// Puts back what an earlier update has left in the clone. The caller has the turn to update.
pub(crate) fn finish(dir: &Path, environment: &Environment) -> Result<Earlier, Error> {
    let of = Dir(dir);
    if let Some(mut before) = Before::read(of)?
        && !before.is_settled()?
    {
        if still_runs(of)? {
            return Ok(Earlier::StillRuns);
        }
        if let Some(left) = before.put_back(of, environment, false)? {
            return Ok(Earlier::Left(left));
        }
    }
    remove_dir(dir)?;
    Ok(Earlier::Done)
}

/// What is not as before an earlier update. Starts no Git as long as nothing is left. The caller has
/// the turn to update.
pub(crate) fn left(dir: &Path) -> Result<Option<Unfinished>, Error> {
    let of = Dir(dir);
    let Some(before) = Before::read(of)? else {
        return Ok(None);
    };
    if !before.is_settled()? {
        let left = before.left(of)?;
        // That Git can still begin to change something.
        if left.is_some() || still_runs(of)? {
            return Ok(left);
        }
    }
    // What the person does from now on has nothing to do with the update anymore.
    remove_dir(dir)?;
    Ok(None)
}

/// Whether Git of the update runs, or something that it has started.
fn still_runs(dir: Dir<'_>) -> Result<bool, Error> {
    let said = dir.said();
    let failed = |error| file_error(&said, &error);
    let file = match File::open(&said) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        file => file.map_err(failed)?,
    };
    match file.try_lock() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(failed(error)),
    }
}

/// `to` is a later commit of the `branch`, which `repo` has. Returns why the branch stays, or
/// `None` if it moved.
pub(crate) fn move_to(
    update: Update<'_>,
    branch: &str,
    to: &str,
) -> Result<Option<WhyNotUpdated>, Error> {
    let Update { repo, tasks, .. } = update;
    let places = worktrees_on(repo, branch)?;
    let used_by = |place: &PathBuf| {
        let of_task = tasks
            .iter()
            .find(|task| canonical(&task.worktree) == *place);
        of_task.map(|task| task.id)
    };
    if let Some(task) = places.iter().find_map(used_by) {
        return Ok(Some(WhyNotUpdated::UsedByTask { task }));
    }
    let place = match &places[..] {
        [] => None,
        [place] => Some(place),
        _ => {
            let places = places.iter().map(|it| it.display().to_string());
            let places: Vec<_> = places.collect();
            let said = format!("it is checked out in {}", places.join(" and in "));
            return Ok(Some(WhyNotUpdated::Git { said }));
        }
    };
    if let Some(why) = finish(update.dir, update.environment)?.why() {
        return Ok(Some(why));
    }
    private::create_dir(update.dir).map_err(|error| file_error(update.dir, &error))?;
    let why = match place {
        None => update.move_ref(branch, to),
        Some(place) => update.merge(place, branch, to),
    }?;
    if !matches!(why, Some(WhyNotUpdated::Unfinished { .. }))
        && let Err(error) = remove_dir(update.dir)
    {
        tracing::warn!(%error, "could not delete the copies of an update");
    }
    Ok(why)
}

impl Update<'_> {
    fn merge(self, place: &Path, branch: &str, to: &str) -> Result<Option<WhyNotUpdated>, Error> {
        let from = resolve_branch(self.repo, branch)?;
        let dir = Dir(self.dir);
        let mut before = Before::look(place, branch, (&from, to))?;
        if let Some(why) = self.no_room(place, &before)? {
            return Ok(Some(why));
        }
        // The merge moves whatever is checked out.
        let head = git(place, ["symbolic-ref", "--quiet", "HEAD"]).line()?;
        if head != Some(format!("refs/heads/{branch}")) {
            let said = "another branch has just been checked out".to_owned();
            return Ok(Some(WhyNotUpdated::Git { said }));
        }
        before.keep(dir)?;
        let ended = self.merge_with_git(place, to);
        let ended = ended.map_err(|error| Error::git("merge", error))?;
        // A hook can fail after the branch has moved.
        if resolve_branch(self.repo, branch)? == to {
            return Ok(None);
        }
        let left = before.put_back(dir, self.environment, ended.was_killed)?;
        Ok(Some(match left {
            None => self.why(&ended),
            Some(left) => WhyNotUpdated::Unfinished {
                said: Some(self.reason(&ended)),
                left,
            },
        }))
    }

    fn merge_with_git(self, place: &Path, to: &str) -> io::Result<Ended> {
        let args = [
            "merge",
            "--quiet",
            "--ff-only",
            // `branch.<name>.mergeOptions` can have any option.
            "--commit",
            "--no-squash",
            "--no-autostash",
            "--no-overwrite-ignore",
            to,
        ];
        self.run(git_with_remote(Hooks::On, self.environment, place, args))
    }

    /// Git deletes a file before it writes the new one, but to put everything back, both have to
    /// fit. What cannot be measured counts as enough.
    fn no_room(self, place: &Path, before: &Before) -> Result<Option<WhyNotUpdated>, Error> {
        let new = self.size_of(place, before.new_blobs())?;
        let [here, there] = [self.dir, place].map(|dir| (dir, self.room.disk(dir)));
        let mut needs = [(here, before.size()?), (there, new)];
        if let (Some(one), Some(other)) = (here.1, there.1)
            && one.id == other.id
        {
            needs[0].1 += new;
        }
        let short = needs.into_iter().find_map(|((dir, disk), needs)| {
            let free = disk?.free;
            (free < needs).then(|| WhyNotUpdated::NoRoom {
                needs,
                free,
                place: in_home(dir, std::env::home_dir().as_deref()),
            })
        });
        Ok(short)
    }

    /// In a partial clone, nobody knows the size of a file before Git has fetched it. Neither does
    /// Git know what a filter makes of one.
    fn size_of<'b>(self, place: &Path, blobs: impl Iterator<Item = &'b str>) -> Result<u64, Error> {
        let list = self.dir.join("blobs");
        let blobs: String = blobs.flat_map(|blob| [blob, "\n"]).collect();
        let list = fs::write(&list, blobs).and_then(|()| File::open(&list));
        let list = list.map_err(|error| file_error(self.dir, &error))?;
        let sizes = git(place, ["cat-file", "--batch-check=%(objectsize)"]);
        let sizes = sizes.env(PROTOCOLS, "").input(list).output()?;
        let sizes = String::from_utf8_lossy(&sizes.stdout);
        Ok(sizes
            .lines()
            .filter_map(|size| size.parse::<u64>().ok())
            .sum())
    }

    /// For a branch that is checked out nowhere. Git also refuses it while a rebase of the branch
    /// goes on.
    fn move_ref(self, branch: &str, to: &str) -> Result<Option<WhyNotUpdated>, Error> {
        let refspec = format!("{to}:refs/heads/{branch}");
        let args = [
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-prune",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--no-auto-maintenance",
            ".",
            &refspec,
        ];
        let ended = self.run(git_with_remote(
            Hooks::On,
            self.environment,
            self.repo,
            args,
        ));
        let ended = ended.map_err(|error| Error::git("fetch", error))?;
        if resolve_branch(self.repo, branch)? == to {
            return Ok(None);
        }
        Ok(Some(self.why(&ended)))
    }

    /// What it says goes into a file, because a hook can leave a process that keeps a pipe open.
    fn run(self, mut command: Command) -> io::Result<Ended> {
        let said = Dir(self.dir).said();
        let to = File::create(&said)?;
        // Git inherits the lock, so the next daemon knows whether it still runs.
        to.lock()?;
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(to)
            // The hooks and filters have to end with Git.
            .process_group(0);
        let mut command = tokio::process::Command::from(command);
        Handle::current().block_on(async {
            let mut git = spawn(command.kill_on_drop(true))?;
            let group = git.id().and_then(|id| Pid::from_raw(id.cast_signed()));
            let stop = |signal| group.map(|group| kill_process_group(group, signal));
            let is_too_late = timeout(self.limit, git.wait()).await.is_err();
            let mut was_killed = false;
            if is_too_late {
                stop(Signal::TERM);
                was_killed = timeout(GRACE, git.wait()).await.is_err();
                if was_killed {
                    stop(Signal::KILL);
                    git.wait().await?;
                }
            }
            Ok(Ended {
                said: String::from_utf8_lossy(&fs::read(&said)?).into_owned(),
                is_too_late,
                was_killed,
            })
        })
    }

    /// Git names each file that is in the way in a line of its own, after a tab.
    fn why(self, ended: &Ended) -> WhyNotUpdated {
        let files = { ended.said.lines() }.filter_map(|line| line.strip_prefix('\t'));
        let files: Vec<_> = files.map(plain).collect();
        if files.is_empty() {
            WhyNotUpdated::Git {
                said: self.reason(ended),
            }
        } else {
            WhyNotUpdated::InTheWay { files }
        }
    }

    fn reason(self, ended: &Ended) -> String {
        if ended.is_too_late {
            return format!("it took longer than {} s", self.limit.as_secs());
        }
        let said = &ended.said;
        let begins = ["fatal: ", "error: "];
        let reason = { said.lines() }
            .find_map(|line| begins.iter().find_map(|begin| line.strip_prefix(begin)))
            .or_else(|| said.lines().map(str::trim).find(|line| !line.is_empty()));
        plain(reason.unwrap_or("it gave no reason").trim_end_matches('.'))
    }
}

/// For a command. `None` if a screen would show it otherwise than it is, because nobody could copy it.
fn word(path: &Path) -> Option<String> {
    let word = shell_word(path.to_str()?);
    (one_line(&word) == word).then_some(word)
}

#[cfg(test)]
mod tests;
