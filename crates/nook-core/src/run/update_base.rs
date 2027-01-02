//! Moving the base branch here to what GitHub has.
//!
//! It only moves forward, and only Git changes files of the person: one that is not as in the last
//! commit stays, and Git refuses the update. Two settings could break that, so they are overridden:
//! `merge.autoStash` would stash their changes and can leave a conflict, and by default Git
//! replaces an ignored file, such as a `.env`, without a word. Their hooks run, as with `git pull`.
//! An update that stopped halfway is [gone on with](halfway) by the next one.

mod halfway;

use std::fs::{self, File};
use std::io;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use nook_protocol::base::WhyNotUpdated;
use nook_protocol::text::plain;

use rustix::process::{Pid, Signal, kill_process_group};
use tokio::runtime::Handle;
use tokio::time::timeout;

use self::halfway::stage;
use crate::Error;
use crate::records::task::Task;
use crate::repository::branch::resolve_branch;
use crate::repository::git::{Hooks, git, git_with_remote};
use crate::run::worktree::worktrees_on;
use crate::system::environment::Environment;
use crate::system::files::{canonical, file_error, remove_dir};
use crate::system::private;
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
    /// A directory of this update alone. It is deleted before and after it.
    pub(crate) dir: &'a Path,
    pub(crate) limit: Duration,
}

/// How a Git with the hooks of the person has ended.
struct Ended {
    said: String,
    is_too_late: bool,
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
    remove_dir(update.dir)?;
    private::create_dir(update.dir).map_err(|error| file_error(update.dir, &error))?;
    let why = match place {
        None => update.move_ref(branch, to),
        Some(place) => update.merge(place, branch, to),
    };
    if let Err(error) = remove_dir(update.dir) {
        tracing::warn!(%error, "could not delete the files of an update that nobody needs anymore");
    }
    why
}

impl Update<'_> {
    fn merge(self, place: &Path, branch: &str, to: &str) -> Result<Option<WhyNotUpdated>, Error> {
        let from = resolve_branch(self.repo, branch)?;
        let why = self.merge_with_git(place, branch, to)?;
        if !matches!(why, Some(WhyNotUpdated::InTheWay { .. })) {
            return Ok(why);
        }
        let Some(halfway) = self.halfway(place, &from, to)? else {
            return Ok(why);
        };
        // A nook that is killed after this leaves entries in the index for files that are like that
        // on the disk. Git leaves the same if a hook refuses, and the next update takes them as they
        // are.
        if !stage(place, &from, &halfway)? {
            return Ok(why);
        }
        let why = self.merge_with_git(place, branch, to);
        // With another commit, the index belongs to that, also if it is from somebody else.
        let head = git(place, ["rev-parse", "--verify", "HEAD"]).line()?;
        if head.as_ref() == Some(&from) {
            stage(place, &halfway, &from)?;
        }
        why
    }

    fn merge_with_git(
        self,
        place: &Path,
        branch: &str,
        to: &str,
    ) -> Result<Option<WhyNotUpdated>, Error> {
        // The merge moves whatever is checked out.
        let head = git(place, ["symbolic-ref", "--quiet", "HEAD"]).line()?;
        if head != Some(format!("refs/heads/{branch}")) {
            let said = "another branch has just been checked out".to_owned();
            return Ok(Some(WhyNotUpdated::Git { said }));
        }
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
        self.moves(
            branch,
            to,
            git_with_remote(Hooks::On, self.environment, place, args),
        )
    }

    fn moves(
        self,
        branch: &str,
        to: &str,
        command: Command,
    ) -> Result<Option<WhyNotUpdated>, Error> {
        let ended = self.run(command)?;
        // A hook can fail after the branch has moved.
        let is_moved = resolve_branch(self.repo, branch)? == to;
        Ok((!is_moved).then(|| self.why(&ended)))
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
        let repo = self.repo;
        self.moves(
            branch,
            to,
            git_with_remote(Hooks::On, self.environment, repo, args),
        )
    }

    /// What it says goes into a file, because a hook can leave a process that keeps a pipe open.
    fn run(self, command: Command) -> Result<Ended, Error> {
        let ended = self.try_to_run(command);
        ended.map_err(|error| Error::failed("could not run Git", error))
    }

    fn try_to_run(self, mut command: Command) -> io::Result<Ended> {
        let said = self.dir.join("said");
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(File::create(&said)?)
            // The hooks and filters have to end with Git.
            .process_group(0);
        let mut command = tokio::process::Command::from(command);
        Handle::current().block_on(async {
            // If the daemon stops, Git goes on alone. Killed, it would leave half of the files.
            let mut git = spawn(&mut command)?;
            let group = git.id().and_then(|id| Pid::from_raw(id.cast_signed()));
            let stop = |signal| group.map(|group| kill_process_group(group, signal));
            let is_too_late = timeout(self.limit, git.wait()).await.is_err();
            if is_too_late {
                stop(Signal::TERM);
                if timeout(GRACE, git.wait()).await.is_err() {
                    stop(Signal::KILL);
                    git.wait().await?;
                }
            }
            Ok(Ended {
                said: String::from_utf8_lossy(&fs::read(&said)?).into_owned(),
                is_too_late,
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

#[cfg(test)]
mod tests;
