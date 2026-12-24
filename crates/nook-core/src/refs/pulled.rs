//! Finding out whether a branch only moved forward to what its remote has.
//!
//! The remote itself is asked. An agent can write the remote-tracking branch, and with it call
//! a commit of its own one of the remote.

use std::path::Path;
use std::time::Duration;

use crate::Error;
use crate::bases::is_ancestor;
use crate::environment::Environment;
use crate::event::RefChange;
use crate::git::{Hooks, git_with_remote, without_logins};
use crate::github::{REMOTE, run};
use crate::pull_request::fetch;

/// How long the remote has to answer.
const TIMEOUT: Duration = Duration::from_secs(30);

/// Whether `change` moved a branch of `repo` forward to a commit that the branch with the same
/// name has on the remote now. No ref of the repository changes. This blocks.
pub(super) fn is_on_remote(
    repo: &Path,
    environment: &Environment,
    change: &RefChange,
) -> Result<bool, Error> {
    let (Some(old), Some(new)) = (&change.old, &change.new) else {
        return Ok(false);
    };
    if !is_ancestor(repo, old, new)? {
        return Ok(false);
    }
    let Some(tip) = tip(repo, environment, &change.name)? else {
        return Ok(false);
    };
    fetch(repo, environment, &tip)?;
    is_ancestor(repo, new, &tip)
}

/// The commit that the remote has for the ref `name`.
fn tip(repo: &Path, environment: &Environment, name: &str) -> Result<Option<String>, Error> {
    let args = ["ls-remote", "--quiet", REMOTE, name];
    let git = git_with_remote(Hooks::Off, environment, repo, args);
    let failed = |detail: &str| Error::git("ls-remote", detail);
    let output = run(git, &[], TIMEOUT).map_err(|error| failed(&error.to_string()))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(failed(&without_logins(said.trim())));
    }
    // Git also lists each ref whose name only ends in `name`.
    let listed = String::from_utf8_lossy(&output.stdout);
    let mut listed = listed.lines().filter_map(|line| line.split_once('\t'));
    let found = listed.find(|(_, other)| *other == name);
    Ok(found.map(|(commit, _)| commit.to_owned()))
}
