//! Moving the base branch here to what GitHub has.
//!
//! It only moves forward, and Git keeps what the person did: it refuses if one of their files is in
//! the way, and nothing has changed then. Two settings could break that, so they are overridden:
//! `merge.autoStash` would stash their changes and can leave a conflict, and by default Git
//! replaces an ignored file, such as a `.env`, without a word. Their hooks run, as with `git pull`.
//!
//! If Git cannot finish, nook puts back what Git [had changed already](before). What that is, is
//! [written down](record) before Git starts. So if nook is killed, the next one [finishes
//! it](Update::finish_earlier), and nothing is deleted as long as something is not back.

mod before;
mod by_git;
mod need;
mod record;

use std::fs::{self, File};
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::process::{Command, Stdio};
use std::time::Duration;

use nook_protocol::base::{Left, WhyNotUpdated};
use nook_protocol::event::{Leader, ProcessGroupStarted};
use nook_protocol::text::plain;
use rustix::process::Signal;
use tokio::runtime::Handle;
use tokio::time::{Instant, timeout};

pub(crate) use self::record::left_in;

use self::before::{Restore, keep};
use self::record::{Record, begin, end};
use crate::Error;
use crate::records::task::Task;
use crate::repository::branch::{find_branch, resolve_branch};
use crate::repository::git::{Hooks, git, git_with_remote};
use crate::run::recovery::groups::stop_of_nobody;
use crate::run::worktree::{is_listed, worktrees_on};
use crate::system::boot::boot_id;
use crate::system::environment::Environment;
use crate::system::error::describe;
use crate::system::files::{canonical, file_error};
use crate::system::launch::{Launched, Output};
use crate::system::left::Trace;
use crate::system::left::group;
use crate::system::paths::is_there;
use crate::system::supervisor::Supervisor;

/// For the hooks, and for filters that fetch a file, as those of Git LFS.
pub(crate) const LIMIT: Duration = Duration::from_mins(10);

/// What the update works with.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Update<'a> {
    pub(crate) repo: &'a Path,
    pub(crate) tasks: &'a [Task],
    pub(crate) environment: &'a Environment,
    pub(crate) supervisor: &'a Supervisor,
    /// A directory for the updates of this branch alone. It is there only as long as one is in the
    /// middle, or has [`Left`] something.
    pub(crate) dir: &'a Path,
    pub(crate) limit: Duration,
}

/// How a Git with the hooks of the person has ended.
struct Ended {
    said: String,
    is_too_late: bool,
    was_killed: bool,
}

/// So long, the filters of a person can say what they make of the files that an update left.
const FILTERS: Duration = Duration::from_mins(1);

enum NotEnded {
    /// So it has changed nothing.
    NeverRan(Error),
    MayRun(Error),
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
    match place {
        None => update.move_ref(branch, to),
        Some(place) => update.merge(place, branch, to),
    }
}

impl Update<'_> {
    fn merge(self, place: &Path, branch: &str, to: &str) -> Result<Option<WhyNotUpdated>, Error> {
        begin(self.dir)?;
        let prepared = self.prepare(place, branch, to);
        let Ok(Ok(mut record)) = prepared else {
            end(self.dir);
            return prepared.map(Result::err);
        };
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
        let command = git_with_remote(Hooks::On, self.environment, place, args);
        let ended = self.run(command, |git| {
            record.git = Some(git);
            record.write(self.dir)
        });
        let ended = match ended {
            Ok(ended) => ended,
            Err(NotEnded::NeverRan(error)) => {
                end(self.dir);
                return Err(error);
            }
            Err(NotEnded::MayRun(error)) => return Err(self.in_the_middle(&error)),
        };
        // A hook can fail after the branch has moved.
        let now = resolve_branch(self.repo, branch);
        if now.map_err(|error| self.in_the_middle(&error))? == to {
            end(self.dir);
            return Ok(None);
        }
        let left = self.restore(&record, ended.was_killed).run();
        let left = left.map_err(|error| self.in_the_middle(&error))?;
        Ok(Some(match self.leave(&record, &left) {
            None => self.why(&ended),
            Some(left) => WhyNotUpdated::Unfinished {
                said: self.reason(&ended),
                left,
            },
        }))
    }

    /// The next one [finishes it](Self::finish_earlier).
    fn in_the_middle(self, error: &Error) -> Error {
        let (why, dir) = (describe(error), self.dir.display());
        Error::other(format!(
            "{why}; what was there before the update is kept in {dir}, and nook puts it back when \
             you update again"
        ))
    }

    fn prepare(
        self,
        place: &Path,
        branch: &str,
        to: &str,
    ) -> Result<Result<Record, WhyNotUpdated>, Error> {
        let from = resolve_branch(self.repo, branch)?;
        let room = self.supervisor.room();
        let record = match keep(room, self.dir, place, branch, (&from, to))? {
            Ok(record) => record,
            Err(why) => return Ok(Err(why)),
        };
        record.write_list(self.dir)?;
        // The merge moves whatever is checked out.
        if !has_checked_out(place, branch)? {
            let said = "another branch has just been checked out".to_owned();
            return Ok(Err(WhyNotUpdated::Git { said }));
        }
        Ok(Ok(record))
    }

    /// Before anything else is done with the branch. Returns what is not as before the last update.
    pub(crate) fn finish_earlier(self) -> Result<Option<Left>, Error> {
        let Some(record) = Record::read(self.dir)? else {
            return Ok(None);
        };
        let has_moved = || {
            let now = find_branch(self.repo, &record.branch)?;
            Ok::<_, Error>((
                now.as_ref() == Some(&record.to),
                now.as_ref() == Some(&record.from),
            ))
        };
        if has_moved()?.0 {
            end(self.dir);
            return Ok(None);
        }
        if let Some(git) = &record.git
            && let Some(runs) = Handle::current().block_on(stop_of_nobody(git, self.dir))
        {
            let branch = &record.branch;
            let why = format!("an earlier update of {branch} did not finish, and {runs}");
            return Err(Error::other(why));
        }
        // It can have moved until Git was stopped.
        let (is_done, stays) = has_moved()?;
        let restore = self.restore(&record, false);
        let has_place =
            || Ok::<_, Error>(is_there(&record.place)? || is_listed(self.repo, &record.place)?);
        let left = if is_done || !has_place()? {
            Vec::new()
        } else if stays && has_checked_out(&record.place, &record.branch)? {
            restore.run()?
        } else {
            restore.still_by_git()?
        };
        Ok(self.leave(&record, &left))
    }

    fn restore<'r>(&'r self, record: &'r Record, was_killed: bool) -> Restore<'r> {
        Restore {
            record,
            dir: self.dir,
            environment: self.environment,
            end: Instant::now() + self.limit.min(FILTERS),
            was_killed,
        }
    }

    /// The copies stay as long as something is left.
    fn leave(self, record: &Record, left: &[usize]) -> Option<Left> {
        let left = record.leave(self.dir, left);
        if left.is_none() {
            end(self.dir);
        }
        left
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
        let command = git_with_remote(Hooks::On, self.environment, self.repo, args);
        begin(self.dir)?;
        let ended = self.run(command, |_| Ok(()));
        end(self.dir);
        let ended = ended.map_err(|(NotEnded::NeverRan(error) | NotEnded::MayRun(error))| error)?;
        if resolve_branch(self.repo, branch)? == to {
            return Ok(None);
        }
        Ok(Some(self.why(&ended)))
    }

    /// Git runs only once `record` has its process group, so that the next nook can stop it.
    ///
    /// What it says goes into a file, because a hook can leave a process that keeps a pipe open.
    fn run(
        self,
        command: Command,
        record: impl FnOnce(ProcessGroupStarted) -> Result<(), Error>,
    ) -> Result<Ended, NotEnded> {
        let (said, supervisor) = (self.dir.join("said"), self.supervisor);
        let never = NotEnded::NeverRan;
        let stderr = File::create(&said).map_err(|error| never(file_error(&said, &error)))?;
        let boot_id = boot_id()
            .map_err(|source| never(Error::failed("could not read the boot ID", source)))?;
        let command = tokio::process::Command::from(command);
        Handle::current().block_on(async {
            let output = Output::To([Stdio::null(), stderr.into()]);
            let (mut git, launch) = supervisor.launch(&command, output, None).map_err(never)?;
            let (pgid, trace) = (git.pgid, git.trace.take());
            let leader = Leader {
                pgid,
                started: group::started(pgid).await,
                mark: trace.as_ref().and_then(Trace::mark),
            };
            if let Err(error) = record(ProcessGroupStarted::new(leader, boot_id)) {
                // The process ends without having run Git.
                drop(launch);
                supervisor.let_be(pgid);
                return Err(never(error));
            }
            match launch.let_go().await {
                Ok(Launched::Runs) => {}
                Ok(Launched::Ended { program }) => {
                    return Err(never(supervisor.never_ran(git, &program).await));
                }
                Err(error) => {
                    supervisor.let_be(pgid);
                    return Err(never(error));
                }
            }
            let mut ended = pin!(git.wait());
            let in_time = timeout(self.limit, &mut ended).await;
            let is_too_late = in_time.is_err();
            let status = if let Ok(status) = in_time {
                supervisor.let_be(pgid);
                status
            } else {
                supervisor.stop(pgid).await.map_err(NotEnded::MayRun)?;
                ended.await
            };
            let status = status.map_err(NotEnded::MayRun)?;
            let text = fs::read(&said).unwrap_or_default();
            Ok(Ended {
                said: String::from_utf8_lossy(&text).into_owned(),
                is_too_late,
                was_killed: status.signal() == Some(Signal::KILL.as_raw()),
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

fn has_checked_out(place: &Path, branch: &str) -> Result<bool, Error> {
    let head = git(place, ["symbolic-ref", "--quiet", "HEAD"]).line()?;
    Ok(head == Some(format!("refs/heads/{branch}")))
}

#[cfg(test)]
mod tests;
