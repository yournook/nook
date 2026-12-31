use std::fs;
use std::path::{Path, PathBuf};

use nook_test_support::{TempHome, TestRepo, git as git_in};
use proptest::collection::vec;
use proptest::prelude::*;

use super::super::git;
use super::*;
use crate::repository::task_git::fixture::Fixture;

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

/// Where the attributes are that select a merge driver for `file`.
#[derive(Debug, Clone, Copy)]
enum Selected {
    /// In the commit of the agent, which is also checked out in the repository.
    Ours,
    /// In the last commit of the base branch.
    Theirs,
    /// In the files of the person, in the repository itself.
    Worktree,
    /// In the Git directory, where Nook starts Git.
    GitDir,
    /// In the file `info/attributes` there, which Nook compares after each run.
    Info,
}

/// Merges two commits that change the same line of `file`, in the Git directory of the repository as
/// Nook does it. Returns whether the `driver` ran that the person has configured as `mine`, and
/// whether there was a conflict.
fn merge_with_driver(selected: Selected, driver: &str, from_base: bool) -> (bool, bool) {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let ran = home.path().join("ran");
    let command = format!("touch '{}'", ran.display());
    repo.git(&["config", "merge.mine.driver", &command]);
    let attributes = format!("file merge={driver}\n");
    let base = repo.write("file", "base\n").commit("base");
    repo.git(&["switch", "--quiet", "--create", "theirs"]);
    if matches!(selected, Selected::Theirs) {
        repo.write(".gitattributes", &attributes);
    }
    let theirs = repo.write("file", "theirs\n").commit("theirs");
    repo.git(&["switch", "--quiet", "--create", "ours", &base]);
    if matches!(selected, Selected::Ours) {
        repo.write(".gitattributes", &attributes);
    }
    let ours = repo.write("file", "ours\n").commit("ours");
    match selected {
        Selected::Ours | Selected::Theirs => {}
        Selected::Worktree => drop(repo.write(".gitattributes", &attributes)),
        Selected::GitDir => drop(repo.write(".git/.gitattributes", &attributes)),
        Selected::Info => drop(repo.write(".git/info/attributes", &attributes)),
    }
    let git_dir = repo.path().join(".git");
    let git = || {
        let git = git(&git_dir, [""; 0]);
        if from_base {
            git.attributes_from(&theirs)
        } else {
            git
        }
    };

    let merged = merge_tree(git, &["--name-only"], [&ours, &theirs]).unwrap();

    (ran.exists(), merged.status.code() == Some(1))
}

/// Without a commit to take them from, Git reads the attributes where it is started, which is a
/// file that an agent can write. With the last commit of the base branch, no other `.gitattributes`
/// counts.
#[test]
fn only_the_base_branch_selects_a_merge_driver_if_the_attributes_come_from_it() {
    for (selected, from_base, is_selected) in [
        (Selected::Ours, false, false),
        (Selected::Theirs, false, false),
        (Selected::Worktree, false, false),
        (Selected::GitDir, false, true),
        (Selected::Info, false, true),
        (Selected::Ours, true, false),
        (Selected::Theirs, true, true),
        (Selected::Worktree, true, false),
        (Selected::GitDir, true, false),
        (Selected::Info, true, true),
    ] {
        let case = format!("{selected:?}, from the base: {from_base}");
        let mine = merge_with_driver(selected, "mine", from_base);
        assert_eq!(mine, (is_selected, !is_selected), "{case}");
        // This one is a part of Git, and hides the conflict.
        let union = merge_with_driver(selected, "union", from_base);
        assert_eq!(union, (false, !is_selected), "{case}");
    }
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

proptest! {
    #[test]
    fn a_conflict_is_only_read_if_all_its_files_are_there(
        files in vec("[^\0]{1,3}", 0..4),
        for_a_person in ".{0,9}",
    ) {
        let list: String = files.iter().flat_map(|file| [file.as_str(), "\0"]).collect();
        let whole = format!("7ree\0{list}\0");
        let printed = format!("{whole}{for_a_person}");

        let merged = Merged::read(false, printed.as_bytes()).unwrap();
        prop_assert_eq!(merged.tree, "7ree");
        prop_assert_eq!(merged.files, files);
        for cut in 0..whole.len() {
            let merged = Merged::read(false, &whole.as_bytes()[..cut]);
            prop_assert!(merged.is_none(), "{merged:?}");
        }
    }
}
