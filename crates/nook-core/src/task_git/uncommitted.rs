//! What is not committed in the worktree of a task, before the worktree goes.
//!
//! `git status` would run in each submodule with the settings of that submodule, which an agent
//! can write, and which can name programs. So the submodules are compared here, with
//! [`compare_submodule`](TaskGit::compare_submodule), which uses only their objects.

use std::path::{Path, PathBuf};

use super::{Compared, TaskGit, gitlinks, known_path, paths, remove};
use crate::Error;
use crate::git::STATUS;

/// What [`TaskGit::uncommitted`] found.
#[derive(Debug)]
pub(crate) struct Uncommitted {
    /// The changes as [`STATUS`] prints them, also those in submodules.
    pub(crate) changes: Vec<String>,
    /// The paths of the submodules, also of those that are not filled in, but without those in
    /// other submodules.
    pub(crate) submodules: Vec<PathBuf>,
}

impl TaskGit {
    /// What is not committed in the worktree. What somebody has staged there or in a submodule
    /// counts too. Ignored files do not, but those in a submodule without a repository do,
    /// because nothing says which files it had. A file that a sparse checkout leaves out is no
    /// change, whatever the index of the worktree says.
    ///
    /// # Errors
    ///
    /// Fails if git fails, or if a submodule cannot be compared.
    pub(crate) fn uncommitted(&self) -> Result<Uncommitted, Error> {
        let copy = self.index.with_extension("own");
        let found = self
            .copy_marked(&copy)
            .and_then(|copied| self.uncommitted_in(copied.map(|_| &*copy), |_| true));
        remove(&copy)?;
        found
    }

    /// What [`uncommitted`](Self::uncommitted) would find after a commit of what this index has.
    pub(crate) fn uncommitted_after_commit(&self) -> Result<Uncommitted, Error> {
        // The second letter is about the worktree. The first one is about what the commit has.
        self.uncommitted_in(Some(&self.index), |change| {
            change.as_bytes().get(1) != Some(&b' ')
        })
    }

    /// What differs from `copy`, that of the index of the worktree itself, or else from that index.
    /// Outside of the submodules, only what `counts`.
    fn uncommitted_in(
        &self,
        copy: Option<&Path>,
        counts: impl Fn(&str) -> bool,
    ) -> Result<Uncommitted, Error> {
        let git = |args: &[&str]| match copy {
            Some(copy) => self.git_in(&self.worktree, copy, args),
            None => self.git_with_its_index(args),
        };
        let status = git(&STATUS);
        let mut changes = status.args(["--ignore-submodules=dirty"]).entries()?;
        changes.retain(|change| counts(change));
        let entries = git(&["ls-files", "--stage", "-z"]).text()?;
        let mut submodules = Vec::new();
        for (path, commit) in gitlinks(&entries) {
            let path = known_path(path)?;
            self.compare_submodule(path, commit, Compared::All, &mut changes)?;
            submodules.push(path.to_path_buf());
        }
        Ok(Uncommitted {
            changes,
            submodules,
        })
    }

    /// The files in the directory of the submodule at `path`, which has no `.git`, also ignored
    /// ones. The paths are relative to the worktree.
    pub(super) fn files_without_repository(&self, path: &Path) -> Result<Vec<PathBuf>, Error> {
        // There is no such index, so Git knows nothing about the submodule.
        let none = self.index.with_extension("none");
        let list = ["ls-files", "--others", "-z"];
        // From the directory itself, because Git does not look into another submodule around it.
        let list = self.git_in(&self.worktree.join(path), &none, list);
        let files = paths(&list.bytes()?).into_iter();
        Ok(files.map(|file| path.join(file)).collect())
    }

    /// The files whose staged content in the submodule at `path` is not that of its `commit`.
    /// Only the index and the objects of the repository in there are used.
    pub(super) fn staged_in(&self, path: &Path, commit: &str) -> Result<Vec<PathBuf>, Error> {
        let index = self.place_in(path, "index")?;
        let objects = self.place_in(path, "objects")?;
        let differs = [
            "diff-index",
            "--cached",
            "--name-only",
            "-z",
            "--ignore-submodules=dirty",
            commit,
        ];
        let differs = self.git_in_submodule(path, &index, &objects, &differs);
        Ok(paths(&differs.bytes()?))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::super::fixture::{Fixture, SUBMODULES};
    use super::*;

    const NONE: [String; 0] = [];

    /// Git needs the filter only for a file that still has its size.
    #[test]
    fn no_filter_of_a_submodule_runs_to_find_or_to_commit_changes() {
        let fixture = Fixture::new();
        for submodule in SUBMODULES {
            let file = format!("{submodule}/file");
            fixture.repo.write(&file, "y\n");
            fixture.has_run();

            assert_eq!(fixture.changes(), [format!(" M {file}")]);
            assert!(!fixture.has_run(), "{submodule}");
            fixture.commit();
            assert!(!fixture.has_run(), "{submodule}");

            fixture.repo.git(&["status"]);
            assert!(fixture.has_run(), "git alone runs it");
            fixture.repo.write(&file, "x\n");
        }
    }

    #[test]
    fn everything_that_would_be_lost_in_a_submodule_is_a_change() {
        let fixture = Fixture::new();
        assert_eq!(fixture.changes(), NONE);
        for submodule in SUBMODULES {
            let path = |name: &str| format!("{submodule}/{name}");
            let (file, new) = (path("file"), path("new"));
            let repo = &fixture.repo;
            repo.write(path("out/built"), "x\n");
            assert_eq!(fixture.changes(), NONE, "it is ignored");

            repo.write(&file, "changed\n");
            assert_eq!(fixture.changes(), [format!(" M {file}")]);
            fixture.in_dir(submodule, &["add", "file"]);
            assert_eq!(fixture.changes(), [format!(" M {file}")], "it is said once");
            repo.write(&file, "x\n");
            assert_eq!(fixture.changes(), [format!("M  {file}")], "only staged");
            fixture.in_dir(submodule, &["reset", "--quiet"]);

            repo.delete(&file);
            assert_eq!(fixture.changes(), [format!(" M {file}")]);
            repo.write(&file, "x\n");

            repo.write(&new, "x\n");
            assert_eq!(fixture.changes(), [format!("?? {new}")]);
            fixture.in_dir(submodule, &["add", "new"]);
            assert_eq!(fixture.changes(), [format!("?? {new}")], "it is said once");
            repo.delete(&new);
            assert_eq!(fixture.changes(), [format!("M  {new}")], "only staged");
            fixture.in_dir(submodule, &["reset", "--quiet"]);
            assert_eq!(fixture.changes(), NONE);
        }
    }

    /// The commit can be nowhere else.
    #[test]
    fn another_commit_in_a_submodule_is_a_change_until_it_is_committed() {
        let fixture = Fixture::new();
        fixture.commit_in("sub/inner");
        assert_eq!(fixture.changes(), [" M sub/inner"]);
        fixture.in_dir("sub", &["update-index", "inner"]);
        let head = fixture.commit_in("sub");
        assert_eq!(fixture.changes(), [" M sub", " M sub/inner"]);

        fixture.commit();

        assert_eq!(fixture.changes(), NONE);
        assert_eq!(fixture.committed("sub"), format!("160000 {head}"));
    }

    /// As one that is not filled in, or whose `.git` is gone.
    #[test]
    fn every_file_in_a_submodule_without_a_repository_is_a_change() {
        for submodule in SUBMODULES {
            let fixture = Fixture::new();
            let dir = fixture.repo.path().join(submodule);
            fs::remove_dir_all(&dir).unwrap();
            fs::create_dir(&dir).unwrap();
            assert_eq!(fixture.changes(), NONE, "it is empty");

            let path = |name: &str| format!("{submodule}/{name}");
            fixture.repo.write(path("file"), "x\n");
            fixture.repo.write(path(".gitignore"), "out/\n");
            fixture.repo.write(path("out/built"), "x\n");
            let files = [".gitignore", "file", "out/built"];
            let files = files.map(|name| format!("?? {submodule}/{name}"));
            assert_eq!(fixture.changes(), files);
        }
    }

    #[test]
    fn a_file_or_a_link_in_the_place_of_a_submodule_is_a_change() {
        for submodule in SUBMODULES {
            let fixture = Fixture::new();
            let dir = fixture.repo.path().join(submodule);
            fs::remove_dir_all(&dir).unwrap();
            fs::write(&dir, "a file\n").unwrap();
            let changed = |kind: &str| [format!(" {kind} {submodule}")];
            // What is in a submodule has one kind only.
            let kind = if submodule == "sub" { "T" } else { "M" };
            assert_eq!(fixture.changes(), changed(kind));

            fs::remove_file(&dir).unwrap();
            symlink("nowhere", &dir).unwrap();
            assert_eq!(fixture.changes(), changed(kind));
        }
    }

    #[test]
    fn a_submodule_that_cannot_be_compared_is_an_error_that_names_it() {
        for submodule in SUBMODULES {
            let fixture = Fixture::new();
            let says = format!("the submodule {submodule} could not be compared: ");
            let git_dir = fixture.git_dir_of(submodule);
            let pointer = fixture.repo.path().join(submodule).join(".git");
            let aside = fixture.home.path().join("aside");
            let breaks = |path: &Path, breaks: &dyn Fn()| {
                fs::rename(path, &aside).unwrap();
                breaks();
                let error = fixture.error();
                assert!(error.starts_with(&says), "{}: {error}", path.display());
                let _ = fs::remove_file(path);
                let _ = fs::remove_dir(path);
                fs::rename(&aside, path).unwrap();
                assert_eq!(fixture.changes(), NONE);
            };
            breaks(&git_dir, &|| {});
            breaks(&git_dir.join("objects"), &|| {});
            // Git alone would take the repository around it.
            breaks(&pointer, &|| fs::create_dir(&pointer).unwrap());
            let index = git_dir.join("index");
            breaks(&index, &|| fs::write(&index, "broken").unwrap());
        }
    }

    /// Nobody would look into such a submodule, because what Git prints is another path.
    #[test]
    fn a_submodule_whose_path_is_not_text_is_an_error() {
        let fixture = Fixture::new();
        let commit = fixture.repo.git(&["rev-parse", "HEAD:sub"]);
        let entry = fixture.home.path().join("entry");
        let line = [format!("160000 {commit}\t").as_bytes(), b"b\xffd\0"].concat();
        fs::write(&entry, line).unwrap();
        let script = "exec git update-index -z --index-info < \"$1\"";
        let mut add = std::process::Command::new("/bin/sh");
        add.args(["-c", script, "sh"]).arg(&entry);
        add.current_dir(fixture.repo.path());
        assert!(crate::spawn::output(&mut add).unwrap().status.success());

        let error = fixture.git().uncommitted().unwrap_err().to_string();

        assert_eq!(
            error,
            Error::non_utf8_path(Path::new("b\u{fffd}d")).to_string()
        );
    }

    /// Git fetches a commit that is missing in a repository that says so, with a program that
    /// its settings name.
    #[test]
    fn no_program_of_a_submodule_runs_to_find_those_in_it() {
        let fixture = Fixture::new();
        let mut git = fixture.git();
        git.remember_submodules().unwrap();
        assert_eq!(git.filled_in, SUBMODULES.map(PathBuf::from));
        fixture.fetch_what_is_missing("sub");
        let missing = "c0de".repeat(10);
        let head = fixture.git_dir_of("sub").join("HEAD");
        fs::write(head, format!("{missing}\n")).unwrap();

        git.remember_submodules().unwrap();

        assert_eq!(git.filled_in, [PathBuf::from("sub")]);
        assert!(!fixture.has_run());
        let _ = crate::bases::has_commit(&fixture.repo.path().join("sub"), &missing);
        assert!(fixture.has_run(), "to look for the commit runs it");
    }

    /// The program can be one that never answers.
    #[test]
    fn nothing_is_fetched_for_a_submodule_also_if_the_repository_around_it_would() {
        let fixture = Fixture::new();
        fixture.fetch_what_is_missing(".");
        let missing = "c0de".repeat(10);
        let head = fixture.git_dir_of("sub").join("HEAD");
        fs::write(head, format!("{missing}\n")).unwrap();
        let entry = format!("160000,{missing},sub");
        fixture.repo.git(&["update-index", "--cacheinfo", &entry]);
        fixture.has_run();
        let mut git = fixture.git();

        git.remember_submodules().unwrap();
        assert!(!fixture.has_run());
        let error = fixture.error();
        assert!(!fixture.has_run());

        let says = "the submodule sub could not be compared: ";
        assert!(error.starts_with(says), "{error}");
        git.staged_in(Path::new("sub"), &missing).unwrap_err();
        assert!(!fixture.has_run());
        let _ = crate::bases::has_commit(fixture.repo.path(), &missing);
        assert!(fixture.has_run(), "to look for the commit runs it");
    }
}
