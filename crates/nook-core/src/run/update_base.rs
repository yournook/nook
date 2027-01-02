//! Moving the base branch here to what GitHub has.
//!
//! It only moves forward, and Git keeps what the person did: it refuses if one of their files is in
//! the way, and nothing has changed then. Two settings could break that, so they are overridden:
//! `merge.autoStash` would stash their changes and can leave a conflict, and by default Git
//! replaces an ignored file, such as a `.env`, without a word. Their hooks run, as with `git pull`.

use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use nook_protocol::base::WhyNotUpdated;
use nook_protocol::text::plain;

use crate::Error;
use crate::records::task::Task;
use crate::repository::branch::resolve_branch;
use crate::repository::git::{Hooks, git_with_remote};
use crate::repository::github::run;
use crate::run::worktree::worktrees_on;
use crate::system::environment::Environment;
use crate::system::files::canonical;

/// For the hooks, and for filters that fetch a file, as those of Git LFS.
const TIMEOUT: Duration = Duration::from_mins(10);

/// `to` is a later commit of the `branch`, which `repo` has. Returns why the branch stays, or
/// `None` if it moved.
pub(crate) fn move_to(
    repo: &Path,
    tasks: &[Task],
    environment: &Environment,
    (branch, to): (&str, &str),
) -> Result<Option<WhyNotUpdated>, Error> {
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
    let output = match &places[..] {
        [] => move_ref(repo, environment, branch, to)?,
        [place] => merge(place, environment, to)?,
        _ => {
            let places = places.iter().map(|it| it.display().to_string());
            let places: Vec<_> = places.collect();
            let said = format!("it is checked out in {}", places.join(" and in "));
            return Ok(Some(WhyNotUpdated::Git { said }));
        }
    };
    // A hook can fail after the branch has moved.
    if resolve_branch(repo, branch)? == to {
        return Ok(None);
    }
    Ok(Some(why(&output)))
}

fn merge(place: &Path, environment: &Environment, to: &str) -> Result<Output, Error> {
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
    let git = git_with_remote(Hooks::On, environment, place, args);
    run(git, &[], TIMEOUT).map_err(|error| Error::git("merge", error))
}

/// For a branch that is checked out nowhere. Git also refuses it while a rebase of the branch goes
/// on.
fn move_ref(
    repo: &Path,
    environment: &Environment,
    branch: &str,
    to: &str,
) -> Result<Output, Error> {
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
    let git = git_with_remote(Hooks::On, environment, repo, args);
    run(git, &[], TIMEOUT).map_err(|error| Error::git("fetch", error))
}

/// Git names each file that is in the way in a line of its own, after a tab.
fn why(output: &Output) -> WhyNotUpdated {
    let said = String::from_utf8_lossy(&output.stderr);
    let files = said.lines().filter_map(|line| line.strip_prefix('\t'));
    let files: Vec<_> = files.map(plain).collect();
    if !files.is_empty() {
        return WhyNotUpdated::InTheWay { files };
    }
    let begins = ["fatal: ", "error: "];
    let reason = { said.lines() }
        .find_map(|line| begins.iter().find_map(|begin| line.strip_prefix(begin)))
        .or_else(|| said.lines().map(str::trim).find(|line| !line.is_empty()));
    let reason = reason.unwrap_or("it gave no reason").trim_end_matches('.');
    WhyNotUpdated::Git {
        said: plain(reason),
    }
}
