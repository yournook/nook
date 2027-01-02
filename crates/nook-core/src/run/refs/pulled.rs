//! The remote itself is asked, because an agent can write the remote-tracking branch, and with it
//! call a commit of its own one of the remote. An agent [cannot push](crate::repository::no_push)
//! to GitHub, but it can push to a remote on this machine.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use nook_protocol::event::RefChange;

use crate::Error;
use crate::records::github_base::Known;
use crate::records::pull_request::{fetch, fetch_within};
use crate::repository::bases::is_ancestor;
use crate::repository::git::{Git, Hooks, git_with_remote, without_logins};
use crate::repository::github::{REMOTE, parse_url, run};
use crate::system::environment::Environment;
use crate::system::error::describe;

/// A run waits that long for the remote.
const TIMEOUT: Duration = Duration::from_secs(30);

const PAUSE: Duration = Duration::from_secs(60);

/// Fetches the commit, but changes no ref. This blocks for at most twice [`TIMEOUT`]. If the remote
/// was silent just now, it is not asked, and this fails at once.
pub(crate) fn newest(repo: &Path, environment: &Environment, base: &str) -> Result<String, Error> {
    let mut newest = newest_of(repo, environment, &[base])?;
    let newest = newest.remove(base);
    newest.ok_or_else(|| Error::other(format!("{REMOTE} has no branch {base:?}")))
}

/// The same for several `branches`, in one question. Those that are not there are left out.
pub(crate) fn newest_of(
    repo: &Path,
    environment: &Environment,
    branches: &[&str],
) -> Result<BTreeMap<String, String>, Error> {
    unless_silent(repo, (TIMEOUT, PAUSE), || {
        let names: Vec<_> = { branches.iter() }
            .map(|branch| format!("refs/heads/{branch}"))
            .collect();
        let mut tips = tips(repo, environment, names.iter().map(String::as_str))?;
        let mut newest = BTreeMap::new();
        for (branch, name) in branches.iter().zip(&names) {
            if let Some(tip) = tips.remove(name) {
                fetch_within(TIMEOUT, repo, environment, &tip)?;
                newest.insert((*branch).to_owned(), tip);
            }
        }
        Ok(newest)
    })
}

/// Fails without asking for a `pause` after `ask` has failed after `timeout` or longer.
fn unless_silent<T>(
    repo: &Path,
    (timeout, pause): (Duration, Duration),
    ask: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    static SILENT: Mutex<BTreeMap<PathBuf, Instant>> = Mutex::new(BTreeMap::new());
    let silent = || SILENT.lock().unwrap_or_else(PoisonError::into_inner);
    let since = silent().get(repo).copied();
    let left = since.and_then(|since| pause.checked_sub(since.elapsed()));
    if left.is_some() {
        return Err(Error::other(format!(
            "{REMOTE} did not answer less than {} seconds ago",
            pause.as_secs()
        )));
    }
    let asked = Instant::now();
    let answer = ask();
    if answer.is_err() && asked.elapsed() >= timeout {
        silent().insert(repo.to_owned(), Instant::now());
    }
    answer
}

/// Whether what `repo` fetches from [`REMOTE`] comes from GitHub.
pub(crate) fn is_from_github(repo: &Path, environment: &Environment) -> Result<bool, Error> {
    let args = ["remote", "get-url", REMOTE];
    let mut url = Git::new(Hooks::Off, Some(environment), repo).args(args);
    let output = url.output()?;
    match output.status.code() {
        Some(0) => {
            let url = String::from_utf8_lossy(&output.stdout);
            Ok(parse_url(url.trim()).is_some())
        }
        // There is no such remote.
        Some(2) => Ok(false),
        _ => Err(url.failure(&output)),
    }
}

/// Only a move forward can be a pull.
pub(super) fn moved_forward<'a>(repo: &Path, change: &'a RefChange) -> Option<&'a str> {
    let (old, new) = (change.old.as_ref()?, change.new.as_ref()?);
    let is_forward =
        change.name.starts_with("refs/heads/") && or_not_known(change, is_ancestor(repo, old, new));
    is_forward.then_some(new)
}

/// Splits off the changes that moved a branch forward to a commit that GitHub has named for it
/// [before](crate::records::github_base). So nook needs not ask, and its own [update](crate::run::update_base)
/// counts as a pull also if GitHub is silent by now.
pub(crate) fn known(
    repo: &Path,
    known: &Known,
    changes: Vec<RefChange>,
) -> (Vec<RefChange>, Vec<RefChange>) {
    { changes.into_iter() }.partition(|change| {
        let branch = change.name.strip_prefix("refs/heads/");
        let new = change.new.as_deref();
        branch.zip(new).is_some_and(|(branch, new)| {
            known.has_named(branch, new) && moved_forward(repo, change).is_some()
        })
    })
}

/// The changes that [`moved`](moved_forward) to a commit that the branch has on the remote now. If
/// the remote does not answer, there are none. No ref of the repository changes. This blocks.
pub(super) fn among(
    repo: &Path,
    environment: &Environment,
    mut moved: Vec<(&RefChange, &str)>,
) -> Vec<String> {
    if moved.is_empty() {
        return Vec::new();
    }
    let names = moved.iter().map(|(change, _)| change.name.as_str());
    let tips = tips(repo, environment, names).unwrap_or_else(|error| {
        let error = describe(&error);
        tracing::warn!(error, "could not ask the remote about the branches");
        HashMap::new()
    });
    moved.retain(|(change, new)| {
        tips.get(&change.name).is_some_and(|tip| {
            let has_it = fetch(repo, environment, tip).and_then(|()| is_ancestor(repo, new, tip));
            or_not_known(change, has_it)
        })
    });
    { moved.into_iter() }
        .map(|(change, _)| change.name.clone())
        .collect()
}

/// What could not be found out counts as no.
fn or_not_known(change: &RefChange, answer: Result<bool, Error>) -> bool {
    answer.unwrap_or_else(|error| {
        let error = describe(&error);
        tracing::warn!(%change, error, "could not compare a branch with the remote");
        false
    })
}

fn tips<'a>(
    repo: &Path,
    environment: &Environment,
    names: impl Iterator<Item = &'a str>,
) -> Result<HashMap<String, String>, Error> {
    // Git also lists each ref whose name only ends in one of these.
    let args = ["ls-remote", "--quiet", REMOTE].into_iter().chain(names);
    let git = git_with_remote(Hooks::Off, environment, repo, args);
    let failed = |detail: &str| Error::git("ls-remote", detail);
    let output = run(git, &[], TIMEOUT).map_err(|error| failed(&error.to_string()))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(failed(&without_logins(said.trim())));
    }
    let listed = String::from_utf8_lossy(&output.stdout);
    let listed = listed.lines().filter_map(|line| line.split_once('\t'));
    Ok(listed
        .map(|(commit, name)| (name.to_owned(), commit.to_owned()))
        .collect())
}

#[cfg(test)]
mod tests;
