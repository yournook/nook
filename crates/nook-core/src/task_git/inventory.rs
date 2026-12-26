//! What the inventory of a worktree asks Git, see `worktree/inventory.rs`.

use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::fmt::Display;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use super::{Compared, LIST_TREE, TaskGit};
use crate::Error;

/// The mode, the object, and the path in a line of `git ls-files --stage` or of `git ls-tree`. In
/// both, two fields have a place of their own, and the one between or after them does not count.
fn entry(line: &[u8], object: usize) -> Option<[&[u8]; 3]> {
    let tab = line.iter().position(|&byte| byte == b'\t')?;
    let mut fields = line[..tab].split(|&byte| byte == b' ');
    let mode = fields.next()?;
    Some([mode, fields.nth(object)?, &line[tab + 1..]])
}

impl TaskGit {
    /// The paths of what is in the index of the worktree itself, and neither in `HEAD` nor in
    /// `tree`. Whether Git ignores the file does not count, nor what a flag in the index says.
    pub(crate) fn staged_in_no_commit(&self, tree: &str) -> Result<BTreeSet<PathBuf>, Error> {
        let entries_of = |commit| self.git(LIST_TREE).args([commit]).bytes();
        let committed = [entries_of("HEAD")?, entries_of(tree)?];
        let committed = committed.iter().flat_map(|it| it.split(|&byte| byte == 0));
        let committed: HashSet<_> = committed.filter_map(|line| entry(line, 1)).collect();
        let staged = self.git_with_its_index(&["ls-files", "--stage", "-z"]);
        let staged = staged.bytes()?;
        let staged = staged.split(|&byte| byte == 0);
        let staged = staged.filter_map(|line| entry(line, 0));
        let lost = staged.filter(|entry| !committed.contains(entry));
        Ok(lost
            .map(|[_, _, path]| OsStr::from_bytes(path).into())
            .collect())
    }

    /// What is not committed in the `repository` at that path in the worktree, and in the
    /// submodules in it, as [`uncommitted`](Self::uncommitted) says it of a submodule.
    ///
    /// # Errors
    ///
    /// Fails also if no commit is checked out there, or if it cannot be read.
    pub(crate) fn uncommitted_in_repository(
        &self,
        repository: &Path,
    ) -> Result<Vec<String>, Error> {
        let failed = |why: &dyn Display| {
            let repository = repository.display();
            Error::other(format!("the repository {repository} cannot be read: {why}"))
        };
        let commit = self.checked_out_in(repository);
        let commit = commit.map_err(|error| failed(&error))?;
        let commit = commit.ok_or_else(|| failed(&"no commit is checked out in it"))?;
        let mut changes = Vec::new();
        let compared = self.compare_submodule(repository, &commit, Compared::All, &mut changes);
        compared.map_err(|error| failed(&error))?;
        Ok(changes)
    }

    /// Whether all `files` are in what is committed around them: in `tree` if `repository` is
    /// empty, and else in the commit that is checked out in the `repository` at that path. The
    /// `files` are relative to that.
    pub(crate) fn are_committed(
        &self,
        tree: &str,
        repository: &Path,
        files: &[PathBuf],
    ) -> Result<bool, Error> {
        let entries = if repository == Path::new("") {
            self.git(LIST_TREE).args([tree]).text()?
        } else {
            self.entries_in(repository)?
        };
        let lines = entries.split_terminator('\0');
        let paths = lines.filter_map(|line| line.split_once('\t'));
        let committed: HashSet<_> = paths.map(|(_, path)| Path::new(path)).collect();
        Ok(files.iter().all(|file| committed.contains(&**file)))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::super::fixture::{Fixture, SUBMODULES};
    use super::*;

    /// Git finds nothing in there, and a repository in it would not be known.
    #[test]
    fn a_repository_that_cannot_be_read_is_not_one_without_submodules() {
        let fixture = Fixture::new();
        let find = || fixture.git().with_submodules(vec!["sub".into()]);
        assert_eq!(find().unwrap(), SUBMODULES.map(PathBuf::from));

        let tree = fixture.in_dir("sub", &["rev-parse", "HEAD^{tree}"]);
        let (dir, file) = tree.split_at(2);
        let objects = fixture.git_dir_of("sub").join("objects");
        fs::remove_file(objects.join(dir).join(file)).unwrap();

        find().unwrap_err();
        let known = fixture.git().submodules_in("HEAD").unwrap();
        assert_eq!(known, [PathBuf::from("sub")]);
    }

    #[test]
    fn a_repository_without_a_commit_cannot_be_compared() {
        let fixture = Fixture::new();
        let look = |path: &str| fixture.git().uncommitted_in_repository(Path::new(path));
        assert_eq!(look("sub").unwrap(), Vec::<String>::new());
        fixture.repo.git(&["init", "--quiet", "new"]);
        let error = look("new").unwrap_err().to_string();
        let says = "the repository new cannot be read: no commit is checked out in it";
        assert!(error.contains(says), "{error}");
    }

    #[test]
    fn all_files_have_to_be_committed_and_in_the_right_place() {
        let fixture = Fixture::new();
        let git = fixture.git();
        let are_committed = |repository: &str, files: &[&str]| {
            let files: Vec<_> = files.iter().map(PathBuf::from).collect();
            git.are_committed("HEAD", Path::new(repository), &files)
                .unwrap()
        };
        assert!(are_committed("", &["code", "sub"]));
        assert!(!are_committed("", &["code", "file"]));
        assert!(are_committed("sub", &["file", "inner"]));
        assert!(!are_committed("sub", &["code"]));
    }
}
