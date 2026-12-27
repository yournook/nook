//! What the inventory of a worktree asks Git, see `worktree/inventory.rs`.

use std::collections::{BTreeSet, HashSet};
use std::ffi::OsStr;
use std::fmt::Display;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use super::{Compared, LIST_TREE, TaskGit};
use crate::Error;
use crate::git::{PROTOCOLS, git};

/// The object of an empty file, in a repository with SHA-1 and in one with SHA-256.
const NO_CONTENT: [&str; 2] = [
    "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391",
    "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813",
];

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
        let paths: HashSet<_> = committed.iter().map(|[_, _, path]| *path).collect();
        // As after `git add -N`, which stages only the path of a file.
        let has_nothing = |[_, object, path]: &[&[u8]; 3]| {
            NO_CONTENT.map(str::as_bytes).contains(object) && paths.contains(path)
        };
        let lost = staged.filter(|entry| !committed.contains(entry) && !has_nothing(entry));
        Ok(lost
            .map(|[_, _, path]| OsStr::from_bytes(path).into())
            .collect())
    }

    /// What is not committed in the `repository` at that path in the worktree, and in the
    /// submodules in it, as [`uncommitted`](Self::uncommitted) says it of a submodule. `None` if it
    /// is certain that no commit was made on the branch that is checked out there.
    ///
    /// # Errors
    ///
    /// Fails also if it cannot be read.
    pub(crate) fn uncommitted_in_repository(
        &self,
        repository: &Path,
    ) -> Result<Option<Vec<String>>, Error> {
        let failed = |why: &dyn Display| {
            let repository = repository.display();
            Error::other(format!("the repository {repository} cannot be read: {why}"))
        };
        let commit = self.checked_out_in(repository);
        let Some(commit) = commit.map_err(|error| failed(&error))? else {
            let has_none = self.ensure_no_commit(repository);
            return has_none.map(|()| None).map_err(|error| failed(&error));
        };
        let mut changes = Vec::new();
        let compared = self.compare_submodule(repository, &commit, Compared::All, &mut changes);
        compared.map_err(|error| failed(&error))?;
        Ok(Some(changes))
    }

    /// Whether it is certain that no commit was made on the branch that is checked out in the
    /// `repository` at that path in the worktree.
    pub(crate) fn has_no_commit(&self, repository: &Path) -> Result<bool, Error> {
        if self.checked_out_in(repository)?.is_some() {
            return Ok(false);
        }
        self.ensure_no_commit(repository).map(|()| true)
    }

    /// Fails if the branch that is checked out in the `repository` is there and cannot be read,
    /// although [`checked_out_in`](Self::checked_out_in) finds no commit then either.
    fn ensure_no_commit(&self, repository: &Path) -> Result<(), Error> {
        let branch = ["--git-dir=.git", "symbolic-ref", "HEAD"];
        let branch = git(&self.worktree.join(repository), branch).env(PROTOCOLS, "");
        branch.run()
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
    use std::os::unix::fs::symlink;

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
    fn a_repository_has_no_commit_only_if_that_is_certain() {
        let fixture = Fixture::new();
        let look = |path: &str| fixture.git().uncommitted_in_repository(Path::new(path));
        assert_eq!(look("sub").unwrap(), Some(Vec::new()));
        fixture
            .repo
            .git(&["init", "--quiet", "--initial-branch=main", "new"]);
        assert_eq!(look("new").unwrap(), None);

        let fails = || {
            let error = look("new").unwrap_err().to_string();
            let begin = "the repository new cannot be read: ";
            assert!(error.contains(begin), "{error}");
        };
        // A link to itself cannot be read, also by root.
        let git_dir = fixture.repo.path().join("new/.git");
        let branch = git_dir.join("refs/heads/main");
        symlink("main", &branch).unwrap();
        fails();
        fs::remove_file(&branch).unwrap();
        fs::write(&branch, "").unwrap();
        fails();
        fs::remove_file(&branch).unwrap();
        assert_eq!(look("new").unwrap(), None);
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
