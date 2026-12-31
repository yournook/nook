//! Finding out which branches only moved forward to what the remote has.
//!
//! The remote itself is asked. An agent can write the remote-tracking branch, and with it call
//! a commit of its own one of the remote.
//!
//! On GitHub, that is enough to know that the commit is not from the agent, because an agent
//! [cannot push](crate::repository::no_push) there. It can push to a remote on this machine.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use nook_protocol::event::RefChange;

use crate::Error;
use crate::records::pull_request::{fetch, fetch_within};
use crate::repository::bases::is_ancestor;
use crate::repository::git::{Git, Hooks, git_with_remote, without_logins};
use crate::repository::github::{REMOTE, parse_url, run};
use crate::system::environment::Environment;
use crate::system::error::describe;

/// How long the remote has to answer. A run waits that long for it before its gates.
const TIMEOUT: Duration = Duration::from_secs(30);

/// How long no other run asks for the [`newest`] commit after one has waited in vain.
const PAUSE: Duration = Duration::from_secs(60);

/// The last commit of the branch `base` on [`REMOTE`], which `repo` has then. No ref of it changes.
/// This blocks for at most twice [`TIMEOUT`]. If the remote was silent just now, it is not asked, and
/// this fails at once.
pub(crate) fn newest(repo: &Path, environment: &Environment, base: &str) -> Result<String, Error> {
    unless_silent(repo, (TIMEOUT, PAUSE), || {
        let name = format!("refs/heads/{base}");
        let mut tips = tips(repo, environment, std::iter::once(name.as_str()))?;
        let Some(tip) = tips.remove(&name) else {
            return Err(Error::other(format!("{REMOTE} has no branch {base:?}")));
        };
        fetch_within(TIMEOUT, repo, environment, &tip)?;
        Ok(tip)
    })
}

/// What `ask` finds out from the remote of `repo`. Once it has failed after `timeout` or longer, this
/// fails without asking until the `pause` is over.
fn unless_silent<T>(
    repo: &Path,
    (timeout, pause): (Duration, Duration),
    ask: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    static SILENT: Mutex<BTreeMap<PathBuf, Instant>> = Mutex::new(BTreeMap::new());
    let silent = || SILENT.lock().unwrap_or_else(PoisonError::into_inner);
    let since = silent().get(repo).copied();
    if since.is_some_and(|since| since.elapsed() < pause) {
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

/// Whether what `repo` fetches from [`REMOTE`] comes from GitHub, with `environment`. Fails if Git
/// does not say where that is.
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

/// The commit to which `change` moved a branch of `repo` forward, if it did. Nothing else can be a pull.
pub(super) fn moved_forward<'a>(repo: &Path, change: &'a RefChange) -> Option<&'a str> {
    let (old, new) = (change.old.as_ref()?, change.new.as_ref()?);
    let is_forward =
        change.name.starts_with("refs/heads/") && or_not_known(change, is_ancestor(repo, old, new));
    is_forward.then_some(new)
}

/// The names of those of the changes that [`moved`](moved_forward) a branch of `repo` to a commit that the
/// branch with the same name has on the remote now. If the remote does not answer, there are
/// none. No ref of the repository changes. This blocks.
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

/// `answer` about `change`, or no if it could not be found out.
fn or_not_known(change: &RefChange, answer: Result<bool, Error>) -> bool {
    answer.unwrap_or_else(|error| {
        let error = describe(&error);
        tracing::warn!(%change, error, "could not compare a branch with the remote");
        false
    })
}

/// The commit that the remote has for each of the refs with these `names`, if it has the ref.
fn tips<'a>(
    repo: &Path,
    environment: &Environment,
    names: impl Iterator<Item = &'a str>,
) -> Result<HashMap<String, String>, Error> {
    // Git also lists each ref whose name only ends in one of the names.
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
