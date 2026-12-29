//! Where the branches of a repository are, here and on GitHub as far as Git knows.

use std::collections::HashMap;
use std::path::Path;

use crate::Error;
use crate::git::git;
use crate::github::REMOTE;
use crate::task::Task;

/// The commit of each branch by its name.
#[derive(Debug, Default)]
pub(super) struct Refs {
    /// Of the branches here.
    pub(super) heads: HashMap<String, String>,
    /// Of those of the remote that Nook pushes to, as the last push from here or the last fetch
    /// left them.
    on_remote: HashMap<String, String>,
}

impl Refs {
    /// Where the branch of `task` was on the remote last, if it was there.
    pub(super) fn on_remote_of(&self, task: &Task) -> Option<&str> {
        self.on_remote.get(&task.branch).map(String::as_str)
    }
}

/// Reads them all with one Git, however many there are.
pub(super) fn refs(repo: &Path) -> Result<Refs, Error> {
    const BRANCHES: &str = "refs/heads/";
    let remote = format!("refs/remotes/{REMOTE}/");
    let format = "--format=%(objectname) %(refname)";
    let listed = git(repo, ["for-each-ref", format, BRANCHES, &remote]).text()?;
    let mut refs = Refs::default();
    for (commit, name) in listed.lines().filter_map(|line| line.split_once(' ')) {
        if let Some(name) = name.strip_prefix(BRANCHES) {
            refs.heads.insert(name.to_owned(), commit.to_owned());
        } else if let Some(name) = name.strip_prefix(&*remote) {
            refs.on_remote.insert(name.to_owned(), commit.to_owned());
        }
    }
    Ok(refs)
}
