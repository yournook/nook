//! Merging two commits without a worktree.

use std::fs::{self, DirBuilder};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::PathBuf;
use std::process::{self, Output};
use std::{env, io};

use super::{Git, PROTOCOLS};
use crate::Error;
use crate::task_git::{file_error, remove_dir};

/// Merges `theirs` into `ours` with `git merge-tree` and the `options`, and returns what it
/// printed. It makes objects only, and ends with status 1 if there is a conflict. `git` gives Git
/// in the repository.
///
/// If both moved a submodule, Git looks for the commits in the submodule. It would fetch one that
/// is missing there with a program that the settings of the submodule name, and an agent can write
/// those. So the merge fetches nothing for a submodule. One whose commit is missing is in conflict.
///
/// # Errors
///
/// Fails if git cannot be run, if it does not know a commit, or if an object is missing.
pub(crate) fn merge_tree(
    git: impl Fn() -> Git,
    options: &[&str],
    [ours, theirs]: [&str; 2],
) -> Result<Output, Error> {
    let merge = || {
        let merge = git()
            .env(PROTOCOLS, "")
            .args(["merge-tree", "--write-tree"]);
        merge.args(options).args([ours, theirs])
    };
    // Git also ends with 1 if it does not know a commit, but it prints no tree then.
    let is_done =
        |output: &Output| matches!(output.status.code(), Some(0 | 1)) && !output.stdout.is_empty();
    let output = merge().output()?;
    if is_done(&output) {
        return Ok(output);
    }
    // The repository itself can be a partial clone, in which files are missing until somebody
    // needs them. This reads all that changed, with all settings of the repository, and never
    // looks into a submodule. It ends with an error if the two have several merge bases.
    let read = |sides: [&str; 2]| {
        let read = git().args(["diff-tree", "-r", "--numstat", "--no-ext-diff"]);
        let read = read.args(["--no-textconv", "--merge-base"]);
        read.args(sides).run().is_ok()
    };
    if read([ours, theirs]) && read([theirs, ours]) {
        let output = merge().output()?;
        if is_done(&output) {
            return Ok(output);
        }
    }
    // To merge the bases first, Git needs more files. The same merge gets them where Git finds no
    // submodule. Only that is different in its result, so the one that counts comes after it.
    let nowhere = Nowhere::new()?;
    let fetching = nowhere.git(&git)?.args(["merge-tree", "--write-tree"]);
    let mut fetching = fetching.args(options).args([ours, theirs]);
    let output = fetching.output()?;
    if !is_done(&output) {
        return Err(fetching.failure(&output));
    }
    let mut again = merge();
    let output = again.output()?;
    if is_done(&output) {
        Ok(output)
    } else {
        Err(again.failure(&output))
    }
}

/// An empty worktree, as far as Git knows, with nothing checked out. Deleted on drop.
///
/// Git finds the repository of a submodule through the worktree, or through the `.gitmodules` in
/// the worktree, in the index, or in `HEAD`. There is none of them here.
struct Nowhere {
    dir: PathBuf,
}

impl Nowhere {
    fn new() -> Result<Self, Error> {
        let name = format!("nook-merge-{}-{:016x}", process::id(), fastrand::u64(..));
        let dir = env::temp_dir().join(name);
        let error = |error: io::Error| file_error(&dir, &error);
        // Fails if somebody else has put something there.
        DirBuilder::new().mode(0o700).create(&dir).map_err(error)?;
        let nowhere = Self { dir: dir.clone() };
        fs::create_dir(nowhere.worktree()).map_err(error)?;
        // Git looks for such a ref only in this directory, so no other worktree can have it.
        let head = "ref: refs/worktree/none\n";
        fs::write(dir.join("HEAD"), head).map_err(error)?;
        Ok(nowhere)
    }

    fn worktree(&self) -> PathBuf {
        self.dir.join("worktree")
    }

    /// Git here, with the objects and the settings of the repository of `git`.
    fn git(&self, git: impl Fn() -> Git) -> Result<Git, Error> {
        let common = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
        let common = git().args(common).path()?;
        // What Git would do in the background after a fetch would outlive this directory.
        let git = git().settings(&["maintenance.auto=false", "gc.auto=0"]);
        Ok(git
            .env("GIT_DIR", &self.dir)
            .env("GIT_COMMON_DIR", common)
            .env("GIT_WORK_TREE", self.worktree())
            .env("GIT_INDEX_FILE", self.dir.join("index")))
    }
}

impl Drop for Nowhere {
    fn drop(&mut self) {
        if let Err(error) = remove_dir(&self.dir) {
            tracing::warn!(%error, "could not delete the directory of a merge");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use nook_test_support::{TempHome, TestRepo, git as git_in};

    use super::super::git;
    use super::*;
    use crate::task_git::fixture::Fixture;

    /// Lets a partial clone fetch single files from `origin`.
    fn allow_partial_clones(origin: &Path) {
        for allowed in ["uploadpack.allowFilter", "uploadpack.allowAnySHA1InWant"] {
            git_in(origin, &["config", allowed, "true"]);
        }
    }

    /// A clone of `origin` without the content of any file, of which `missing` are not there.
    fn partial_clone(home: &TempHome, origin: &TestRepo, missing: usize) -> PathBuf {
        allow_partial_clones(origin.path());
        let url = format!("file://{}", origin.path().display());
        let clone = ["clone", "--quiet", "--bare", "--filter=blob:none", &url];
        git_in(home.path(), &[&clone[..], &["clone"]].concat());
        let clone = home.path().join("clone");
        let list = ["rev-list", "--all", "--objects", "--missing=print"];
        let list = git_in(&clone, &list);
        assert_eq!(list.matches('?').count(), missing, "{list}");
        clone
    }

    /// Makes a commit on top of `parents` with `content` in the file, and returns it.
    fn commit_on(repo: &TestRepo, parents: &[&str], content: &str) -> String {
        repo.write("file", content).git(&["add", "file"]);
        let tree = repo.git(&["write-tree"]);
        let parents = parents.iter().flat_map(|parent| ["-p", *parent]);
        let mut commit = vec!["commit-tree", "-m", "a commit", &tree];
        commit.extend(parents);
        let commit = repo.git(&commit);
        repo.git(&["update-ref", &format!("refs/heads/at-{commit}"), &commit]);
        commit
    }

    /// Each merge of the bases needs files that no commit near the two sides has.
    #[test]
    fn a_partial_clone_gets_the_files_that_a_merge_with_several_bases_needs() {
        let home = TempHome::new();
        let origin = TestRepo::init(home.path().join("origin"));
        let commit = |parents: &[&str], changed: [&str; 6]| {
            let lines = ["1", "a", "2", "b", "3", "c", "4", "d", "5", "e", "6", "f"];
            let mut content = String::new();
            for (index, line) in lines.iter().enumerate() {
                // Something unchanged is between two lines that change.
                let line = if index % 2 == 0 {
                    changed[index / 2]
                } else {
                    line
                };
                content.push_str(line);
                content.push('\n');
            }
            commit_on(&origin, parents, &content)
        };
        let base = commit(&[], ["1", "2", "3", "4", "5", "6"]);
        let first = commit(&[&base], ["one", "2", "3", "4", "5", "6"]);
        let second = commit(&[&base], ["1", "two", "3", "4", "5", "6"]);
        // Each has something of its own that is not in what it merges.
        let third = commit(&[&first, &second], ["one", "two", "three", "4", "5", "6"]);
        let fourth = commit(&[&second, &first], ["one", "two", "3", "four", "5", "6"]);
        let sides = [&*third, &*fourth];
        let ours = commit(&sides, ["one", "two", "three", "four", "five", "6"]);
        let theirs = commit(&sides, ["one", "two", "three", "four", "5", "six"]);
        let bases = origin.git(&["merge-base", "--all", &ours, &theirs]);
        assert_eq!(bases.lines().count(), 2, "{bases}");
        let clone = partial_clone(&home, &origin, 7);

        let merged = merge_tree(|| git(&clone, [""; 0]), &[], [&ours, &theirs]).unwrap();

        assert!(merged.status.success(), "{merged:?}");
        let tree = String::from_utf8(merged.stdout).unwrap();
        let file = git_in(&clone, &["show", &format!("{}:file", tree.trim())]);
        let expected = "one\na\ntwo\nb\nthree\nc\nfour\nd\nfive\ne\nsix\nf";
        assert_eq!(file, expected);
        git_in(&clone, &["fsck", "--connectivity-only"]);
    }

    #[test]
    fn the_empty_worktree_of_a_merge_is_deleted() {
        let nowhere = Nowhere::new().unwrap();
        let dir = nowhere.dir.clone();
        assert!(nowhere.worktree().is_dir());
        drop(nowhere);
        assert!(!dir.exists());
    }

    /// The repository may fetch what it lacks, and the submodule may not at the same time.
    #[test]
    fn only_the_repository_fetches_if_both_sides_also_moved_a_submodule() {
        for has_several_bases in [false, true] {
            let fixture = Fixture::new();
            let repo = &fixture.repo;
            let base = repo.head();
            let side = |branch: &str, content: &str, sub: &str| {
                repo.git(&["switch", "--quiet", "--create", branch, &base]);
                repo.write("code", content).git(&["add", "code"]);
                let entry = format!("160000,{},sub", sub.repeat(10));
                repo.git(&["update-index", "--cacheinfo", &entry]);
                repo.git(&["commit", "--quiet", "--message", branch]);
                repo.head()
            };
            let mut sides = [
                side("ours", "ours\n", "c0de"),
                side("theirs", "theirs\n", "beef"),
            ];
            if has_several_bases {
                let [ours, theirs] = &sides;
                sides = [("ours", theirs), ("theirs", ours)].map(|(branch, other)| {
                    repo.git(&["switch", "--quiet", branch]);
                    repo.git(&["merge", "--quiet", "--strategy=ours", "--no-edit", other]);
                    repo.head()
                });
            }
            let [ours, theirs] = &sides;
            let bases = repo.git(&["merge-base", "--all", ours, theirs]);
            assert_eq!(bases.lines().count() > 1, has_several_bases);
            let origin = fixture.home.path().join("origin");
            let clone = ["clone", "--quiet", "--bare", ".", origin.to_str().unwrap()];
            repo.git(&clone);
            allow_partial_clones(&origin);
            let blob = repo.git(&["rev-parse", "ours:code"]);
            let (dir, name) = blob.split_at(2);
            let object = repo.path().join(".git/objects").join(dir).join(name);
            fs::remove_file(&object).unwrap();
            let url = format!("file://{}", origin.display());
            for (name, value) in [
                ("core.repositoryFormatVersion", "1"),
                ("extensions.partialClone", "origin"),
                ("remote.origin.url", &url),
            ] {
                repo.git(&["config", name, value]);
            }
            fixture.fetch_what_is_missing("sub");
            fixture.has_run();

            let options = ["--name-only", "--no-messages"];
            let merged = merge_tree(|| git(repo.path(), [""; 0]), &options, [ours, theirs]);

            let merged = merged.unwrap();
            assert!(!fixture.has_run(), "{has_several_bases}");
            assert_eq!(merged.status.code(), Some(1));
            let printed = String::from_utf8(merged.stdout).unwrap();
            assert!(printed.ends_with("\ncode\nsub\n"), "{printed}");
        }
    }

    #[test]
    fn a_partial_clone_gets_the_files_that_a_merge_needs() {
        let home = TempHome::new();
        let origin = TestRepo::init(home.path().join("origin"));
        let base = origin.write("file", "1\n2\n3\n4\n5\n").commit("base");
        let ours = origin.write("file", "one\n2\n3\n4\n5\n").commit("ours");
        origin.git(&["switch", "--quiet", "--create", "other", &base]);
        let theirs = origin.write("file", "1\n2\n3\n4\nfive\n").commit("theirs");
        let clone = partial_clone(&home, &origin, 3);
        // Where to fetch from can depend on where the repository is.
        let url = git_in(&clone, &["config", "remote.origin.url"]);
        let instead = format!("url.{url}.insteadOf");
        for args in [
            &["remote.origin.url", "work:app"][..],
            &["extensions.worktreeConfig", "true"],
            &["--worktree", &instead, "work:app"],
        ] {
            git_in(&clone, &[&["config"], args].concat());
        }

        let merged = merge_tree(|| git(&clone, [""; 0]), &[], [&ours, &theirs]).unwrap();

        assert!(merged.status.success());
        let tree = String::from_utf8(merged.stdout).unwrap();
        let file = format!("{}:file", tree.trim());
        assert_eq!(git_in(&clone, &["show", &file]), "one\n2\n3\n4\nfive");
    }

    #[test]
    fn a_commit_that_is_not_there_is_an_error_that_names_it() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let head = repo.write("file", "x\n").commit("one");
        let missing = "c0de".repeat(10);
        let merged = merge_tree(|| git(repo.path(), [""; 0]), &[], [&head, &missing]);
        let error = merged.unwrap_err().to_string();
        assert!(error.contains("merge-tree"), "{error}");
        assert!(error.contains(&missing), "{error}");
    }
}
