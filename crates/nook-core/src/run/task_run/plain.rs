//! Whether a merge with the base branch can be brought into a worktree by just writing files.
//!
//! Nobody asked for that merge. So its files are looked at before the branch moves, and a merge that
//! needs more than that is left out. Then the move takes moments and needs no network, no filter can
//! hang in it, and the worktree matches the commit after it.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::path::Path;

use crate::Error;
use crate::repository::git::{Git, git};
use crate::repository::task_git::GITLINK;
use crate::run::commit::ALL_SUBMODULES;

/// Makes sure that Git has just plain files to write to get from `commit` to `merged`, and that the
/// repository `repo` has them all. The files are written to a new directory in `dir` to see that.
///
/// # Errors
///
/// Fails with the reason why the merge has to be left out.
pub(super) fn ensure_plain(
    repo: &Path,
    dir: &Path,
    commit: &str,
    merged: &str,
) -> Result<(), Error> {
    let left_out = |why: &str| Err(Error::other(format!("the merge {why}")));
    if changes_submodule(repo, commit, merged)? {
        // The move would leave its files as they are, and no commit matches them then.
        return left_out("changes a submodule");
    }
    if shows_ignored(repo, commit, merged)? {
        // One of them can hold a password, and Nook commits every file that Git shows.
        return left_out("changes a .gitignore, so files that were ignored could be committed");
    }
    let changed = ["diff-tree", "-r", "-z", "--name-only", "--no-renames"];
    let changed = || git(repo, changed).args([commit, merged]);
    let attributes = changed().args(["--", ":(glob)**/.gitattributes"]);
    if !attributes.bytes()?.is_empty() {
        // Files that it does not change could look changed after it.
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
    // It says with its status that files are missing, which is so for all that do not change.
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

/// The first file with a filter, and that, in what `git check-attr -z` printed: a path, the
/// attribute, and its value for each file.
pub(crate) fn first_filter(printed: &[String]) -> Option<(&str, &str)> {
    printed.chunks(3).find_map(|entry| match entry {
        [_, _, value] if ["unspecified", "unset"].contains(&&**value) => None,
        [path, _, value] => Some((&**path, &**value)),
        // Nothing that Git prints, so nobody knows.
        _ => Some(("?", "?")),
    })
}

/// The first of the `added` paths for which `merged` has another one that differs from it, or from a
/// directory of it, only in upper and lower case, if the disk of `repo` takes both for the same. The
/// worktree can only have one of them then, and never matches the commit.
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
    // How each path and each directory of one is written, by what the disk takes it for.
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

/// Whether `commit` and `merged` have a submodule at different commits.
fn changes_submodule(repo: &Path, commit: &str, merged: &str) -> Result<bool, Error> {
    let changed = ["diff-tree", "-r", "--raw", "--no-renames", ALL_SUBMODULES];
    let changed = git(repo, changed).args([commit, merged]).text()?;
    // Both modes come first in each line.
    let mut modes = { changed.lines() }.flat_map(|line| line.split([':', ' ']).skip(1).take(2));
    Ok(modes.any(|mode| mode == GITLINK))
}

/// Whether Git may ignore fewer files with the `.gitignore` files of `merged` than with those of
/// `commit`. A line that is only added cannot do that, unless it says what not to ignore.
fn shows_ignored(repo: &Path, commit: &str, merged: &str) -> Result<bool, Error> {
    let patch = ["diff-tree", "-r", "-p", "--unified=0", "--text"];
    let patch = git(repo, patch).args(["--no-ext-diff", "--no-textconv", "--no-renames"]);
    let patch = patch.args([commit, merged, "--", ":(glob)**/.gitignore"]);
    let patch = patch.text()?;
    let mut is_content = false;
    Ok(patch.lines().any(|line| {
        // The names of the files begin with the same characters as the lines in them.
        is_content = line.starts_with("@@") || is_content && !line.starts_with("diff ");
        // Git skips a byte order mark.
        let shows = line.starts_with("+!") || line.starts_with("+\u{feff}!");
        is_content && (line.starts_with('-') || shows)
    }))
}

/// Reads the files that differ between `commit` and `merged`. A partial clone fetches those that it
/// lacks, and does it all at once here.
fn get_files(repo: &Path, commit: &str, merged: &str) -> Result<(), Error> {
    let read = ["diff-tree", "-r", "--numstat", "--no-ext-diff"];
    let read = git(repo, read).args(["--no-textconv", "--no-renames"]);
    read.args([commit, merged]).run()
}

#[cfg(test)]
mod tests;
