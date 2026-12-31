//! Nobody asked for a merge with the base branch. So one that needs more than writing files is left
//! out. Then the move takes moments and needs no network, no filter can hang in it, and the
//! worktree matches the commit after it.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::path::Path;

use crate::Error;
use crate::repository::git::{Git, git};
use crate::repository::task_git::GITLINK;
use crate::run::commit::ALL_SUBMODULES;

/// The files are written to a new directory in `dir` to see that Git can write them, so the
/// repository has them all then.
pub(super) fn ensure_plain(
    repo: &Path,
    dir: &Path,
    commit: &str,
    merged: &str,
) -> Result<(), Error> {
    let left_out = |why: &str| Err(Error::other(format!("the merge {why}")));
    if changes_submodule(repo, commit, merged)? {
        // Git would leave the files of the submodule as they are.
        return left_out("changes a submodule");
    }
    if shows_ignored(repo, commit, merged)? {
        // Nook commits every file that Git shows, also one with a password.
        return left_out("changes a .gitignore, so files that were ignored could be committed");
    }
    let changed = ["diff-tree", "-r", "-z", "--name-only", "--no-renames"];
    let changed = || git(repo, changed).args([commit, merged]);
    let attributes = changed().args(["--", ":(glob)**/.gitattributes"]);
    if !attributes.bytes()?.is_empty() {
        // Other files could look changed after it.
        return left_out("changes a .gitattributes");
    }
    let added = changed().args(["--diff-filter=A"]).entries()?;
    if let Some(path) = differs_in_case(repo, merged, &added)? {
        return left_out(&format!(
            "adds {path:?} beside a path that differs from it only in upper and lower case, which the \
             disk does not tell apart"
        ));
    }
    let written = changed().args(["--diff-filter=d"]).bytes()?;
    if written.is_empty() {
        return Ok(());
    }
    let list = dir.join("written");
    fs::write(&list, written).map_err(|error| failed(&list, error))?;
    let files = dir.join("files");
    fs::create_dir(&files).map_err(|error| failed(&files, error))?;
    let git_there = || {
        git(&files, [""; 0])
            // It would be written to the repository.
            .settings(&["core.splitIndex=false"])
            .env("GIT_DIR", repo)
            .env("GIT_WORK_TREE", &files)
            .env("GIT_INDEX_FILE", dir.join("index"))
            .attributes_from(merged)
    };
    let reads_list = |git: Git| {
        let list = File::open(&list).map_err(|error| failed(&list, error))?;
        Ok::<_, Error>(git.input(list))
    };
    // Before anything that would run one.
    let filters = git_there().args(["check-attr", "-z", "--stdin", "filter"]);
    if let Some((path, filter)) = first_filter(&reads_list(filters)?.entries()?) {
        return left_out(&format!("has {path:?}, which needs the filter {filter:?}"));
    }
    get_files(repo, commit, merged)?;
    git_there().args(["read-tree", merged]).run()?;
    let write = git_there().args(["checkout-index", "-z", "--stdin"]);
    reads_list(write)?.run()?;
    // The status of this command says that files are missing.
    let refresh = ["update-index", "-q", "--refresh"];
    git_there().args(refresh).find()?;
    let differ = ["diff-files", "--name-only", "-z", "--diff-filter=d"];
    let differ = { git_there().args(differ) }.args(["--ignore-submodules=all", "--no-ext-diff"]);
    if let Some(path) = differ.entries()?.first() {
        return left_out(&format!(
            "has {path:?}, which does not fit its .gitattributes, so Git shows it as changed right \
             after it has written it"
        ));
    }
    Ok(())
}

fn failed(path: &Path, error: std::io::Error) -> Error {
    Error::failed(format!("could not write {}", path.display()), error)
}

/// `git check-attr -z` prints a path, the attribute, and its value for each file.
pub(crate) fn first_filter(printed: &[String]) -> Option<(&str, &str)> {
    printed.chunks(3).find_map(|entry| match entry {
        [_, _, value] if ["unspecified", "unset"].contains(&&**value) => None,
        [path, _, value] => Some((&**path, &**value)),
        // Git never prints this.
        _ => Some(("?", "?")),
    })
}

/// The worktree can only have one of two paths that the disk takes for the same, and never matches
/// the commit then. Directories count too.
fn differs_in_case<'a>(
    repo: &Path,
    merged: &str,
    added: &'a [String],
) -> Result<Option<&'a String>, Error> {
    let setting = ["config", "--type=bool", "--get", "core.ignoreCase"];
    if git(repo, setting).line()?.as_deref() != Some("true") {
        return Ok(None);
    }
    let all = git(repo, ["ls-tree", "-r", "-z", "--name-only", merged]).entries()?;
    // Each spelling of a path, by what the disk takes it for.
    let mut written: HashMap<String, HashSet<&Path>> = HashMap::new();
    for path in all.iter().flat_map(|path| Path::new(path).ancestors()) {
        written.entry(folded(path)).or_default().insert(path);
    }
    let is_twice = |path: &Path| written.get(&folded(path)).is_some_and(|all| all.len() > 1);
    let mut added = added.iter();
    Ok(added.find(|path| Path::new(path).ancestors().any(is_twice)))
}

fn folded(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

fn changes_submodule(repo: &Path, commit: &str, merged: &str) -> Result<bool, Error> {
    let changed = ["diff-tree", "-r", "--raw", "--no-renames", ALL_SUBMODULES];
    let changed = git(repo, changed).args([commit, merged]).text()?;
    // Both modes come first in each line.
    let mut modes = { changed.lines() }.flat_map(|line| line.split([':', ' ']).skip(1).take(2));
    Ok(modes.any(|mode| mode == GITLINK))
}

/// A line that is only added to a `.gitignore` cannot do that, unless it says what not to ignore.
fn shows_ignored(repo: &Path, commit: &str, merged: &str) -> Result<bool, Error> {
    let patch = ["diff-tree", "-r", "-p", "--unified=0", "--text"];
    let patch = git(repo, patch).args(["--no-ext-diff", "--no-textconv", "--no-renames"]);
    let patch = patch.args([commit, merged, "--", ":(glob)**/.gitignore"]);
    let patch = patch.text()?;
    let mut is_content = false;
    Ok(patch.lines().any(|line| {
        // The names of the files begin with the same characters.
        is_content = line.starts_with("@@") || is_content && !line.starts_with("diff ");
        // Git skips a byte order mark.
        let shows = line.starts_with("+!") || line.starts_with("+\u{feff}!");
        is_content && (line.starts_with('-') || shows)
    }))
}

/// A partial clone fetches the files that it lacks, all at once here.
fn get_files(repo: &Path, commit: &str, merged: &str) -> Result<(), Error> {
    let read = ["diff-tree", "-r", "--numstat", "--no-ext-diff"];
    let read = git(repo, read).args(["--no-textconv", "--no-renames"]);
    read.args([commit, merged]).run()
}

#[cfg(test)]
mod tests;
