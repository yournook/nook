use std::fmt::Write as _;
use std::os::unix::fs::{MetadataExt as _, symlink};
use std::path::PathBuf;
use std::process::Command;
use std::thread::sleep;
use std::time::Duration;

use nook_test_support::{TempHome, TestRepo, git};

use super::super::MAX_LISTED;
use super::super::fixture::Fixture;
use super::staged::Expected;
use super::*;
use crate::repository::bases::Bases;
use crate::repository::changes::{Changes, Compared};
use crate::repository::prepared::made::LeftOut;

/// What puts only `app` and the files at the root in the worktree, with cone mode and without.
/// With a sparse index, that of the worktree has one entry for all of `other`.
pub(super) const MODES: [&[&str]; 3] = [
    &["sparse-checkout", "set", "--cone", "app"],
    &["sparse-checkout", "set", "--cone", "--sparse-index", "app"],
    &["sparse-checkout", "set", "--no-cone", "/*", "!/other/"],
];

pub(super) const NONE: [&str; 0] = [];

/// A worktree of a repository with the files `code`, `app/code`, and `other/file`.
pub(super) struct Sparse {
    pub(super) home: TempHome,
    pub(super) repo: TestRepo,
    pub(super) worktree: PathBuf,
}

impl Sparse {
    pub(super) fn new(mode: &[&str]) -> Self {
        let begins = ["sparse", &mode.join(" ")];
        let (home, _) = TempHome::copy_of(&begins, || Self::with(mode, |_| {}).home);
        Self::in_home(home)
    }

    /// With the files that are in `home` already.
    pub(super) fn in_home(home: TempHome) -> Self {
        Self {
            repo: TestRepo::at(home.path().join("repo")),
            worktree: home.path().join("worktree"),
            home,
        }
    }

    /// With what `add` adds to the first commit. It is no copy, so `add` can be anything.
    pub(super) fn with(mode: &[&str], add: impl FnOnce(&TestRepo)) -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        for path in ["code", "app/code", "other/file"] {
            repo.write(path, "x\n");
        }
        repo.git(&["add", "--all"]);
        add(&repo);
        repo.git(&["commit", "--quiet", "--message", "initial commit"]);
        let sparse = Self::in_home(home);
        let add = ["worktree", "add", "--quiet", "--no-checkout", "-b", "task"];
        repo.git(&[&add[..], &[sparse.worktree.to_str().unwrap()]].concat());
        sparse.git(mode);
        sparse.git(&["reset", "--quiet", "--hard"]);
        sparse
    }

    pub(super) fn git(&self, args: &[&str]) -> String {
        git(&self.worktree, args)
    }

    pub(super) fn write(&self, path: &str, content: &str) {
        let path = self.worktree.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    pub(super) fn delete(&self, path: &str) {
        fs::remove_file(self.worktree.join(path)).unwrap();
    }

    pub(super) fn open(&self) -> TaskGit {
        TaskGit::open(&self.worktree, self.home.path().join("index")).unwrap()
    }

    /// What differs from the commit before a check, and before the worktree goes, which has to
    /// be the same.
    pub(super) fn changes(&self) -> Vec<String> {
        let git = self.open();
        let mut changes = git.uncommitted().unwrap().changes;
        changes.sort();
        let matches = git.ensure_matches(&git.head().unwrap(), &LeftOut::default());
        let error = matches.map_or_else(|error| error.to_string(), |()| String::new());
        assert_eq!(error.is_empty(), changes.is_empty(), "{error}\n{changes:?}");
        for change in &changes {
            assert!(error.contains(&format!("\n{change}")), "{error}");
        }
        let left = ["own", "paths"].map(|name| self.home.path().join("index").with_extension(name));
        assert!(!left.iter().any(|left| left.exists()));
        changes
    }

    fn commit(&self) {
        let git = self.open();
        git.read("HEAD").unwrap();
        git.add_changes(&LeftOut::default()).unwrap();
        let commit = ["commit", "--quiet", "--allow-empty", "--message", "all"];
        git.git(commit).run().unwrap();
        git.publish_index().unwrap();
    }
}

#[test]
fn only_a_file_that_is_outside_and_not_there_is_no_change() {
    for mode in MODES {
        let sparse = Sparse::new(mode);
        assert!(!sparse.worktree.join("other").exists());
        assert_eq!(sparse.changes(), NONE);
        sparse.write("app/code", "changed\n");
        sparse.commit();
        assert_eq!(sparse.changes(), NONE);
        assert_eq!(sparse.git(&["status", "--porcelain"]), "");

        sparse.delete("app/code");
        assert_eq!(sparse.changes(), [" D app/code"]);
        sparse.write("app/code", "changed\n");

        sparse.write("other/file", "x\n");
        assert_eq!(sparse.changes(), NONE, "it is as in the commit");
        sparse.write("other/file", "mine\n");
        assert_eq!(sparse.changes(), [" M other/file"]);
        sparse.write("other/new", "mine\n");
        assert_eq!(sparse.changes(), [" M other/file", "?? other/new"]);
        // With this, Git does not look whether a file with the bit is there.
        sparse.git(&["config", "sparse.expectFilesOutsideOfPatterns", "true"]);
        sparse.git(&["update-index", "--skip-worktree", "other/file"]);
        assert_eq!(sparse.changes(), [" M other/file", "?? other/new"]);
    }
}

/// Nook made such an index before it knew about sparse checkouts, and an agent can too.
#[test]
fn the_bits_in_the_index_of_the_worktree_do_not_count() {
    for mode in MODES {
        let sparse = Sparse::new(mode);
        sparse.git(&["read-tree", "--empty"]);
        sparse.git(&["read-tree", "HEAD"]);
        let status = sparse.git(&["status", "--porcelain"]);
        assert!(status.contains("D other/file"), "{status}");
        assert_eq!(sparse.changes(), NONE);

        sparse.git(&["config", "sparse.expectFilesOutsideOfPatterns", "true"]);
        sparse.git(&["update-index", "--skip-worktree", "app/code", "code"]);
        sparse.write("app/code", "changed\n");
        sparse.delete("code");
        let status = sparse.git(&["status", "--porcelain"]);
        assert!(!status.contains("code"), "{status}");
        assert_eq!(sparse.changes(), [" D code", " M app/code"]);
    }
}

/// What somebody has staged is nowhere else.
#[test]
fn what_is_staged_outside_the_patterns_or_in_conflict_is_a_change() {
    for mode in MODES {
        let sparse = Sparse::new(mode);
        sparse.write("other/file", "staged\n");
        sparse.git(&["add", "--sparse", "other/file"]);
        sparse.delete("other/file");
        let uncommitted = || sparse.open().uncommitted().unwrap().changes;
        assert_eq!(uncommitted(), ["M  other/file"]);
        sparse.git(&["reset", "--quiet", "--hard"]);
        assert_eq!(uncommitted(), NONE);

        let blob = sparse.git(&["rev-parse", "HEAD:code"]);
        let mut stages = format!("0 {} 0\tother/file\n", "0".repeat(40));
        for stage in 1..=3 {
            let _ = writeln!(stages, "100644 {blob} {stage}\tother/file");
        }
        index_info(&sparse.worktree, &stages);
        let conflict = uncommitted();
        assert!(
            conflict.contains(&"UU other/file".to_owned()),
            "{conflict:?}"
        );

        // Without an index, everything is staged as deleted.
        let own = sparse.git(&["rev-parse", "--path-format=absolute", "--git-path", "index"]);
        fs::remove_file(own).unwrap();
        assert!(uncommitted().contains(&"D  code".to_owned()));
        sparse.git(&["read-tree", "--empty"]);
        assert!(uncommitted().contains(&"D  code".to_owned()));
    }
}

/// A commit of the files in the worktree would not have it.
#[test]
fn an_index_with_something_that_nothing_else_has_is_not_replaced() {
    for mode in MODES {
        let sparse = Sparse::new(mode);
        let git = sparse.open();
        let replace = || {
            let error = git.read_to_replace(&Expected::default()).err();
            assert!(!sparse.home.path().join("index.own").exists());
            error.map(|error| error.to_string())
        };
        let refused = |path: &str| {
            let error = replace().unwrap();
            let says = format!("a change of {path} is staged but not committed, ");
            assert!(error.starts_with(&says), "{error}");
            sparse.git(&["reset", "--quiet"]);
            assert_eq!(replace(), None);
        };
        assert_eq!(replace(), None);
        for path in ["other/file", "other/new"] {
            sparse.write(path, "staged\n");
            sparse.git(&["add", "--sparse", path]);
            assert_eq!(replace(), None, "it is there, and compared later");
            sparse.delete(path);
            refused(path);
        }
        sparse.git(&["rm", "--quiet", "--cached", "--sparse", "other/file"]);
        refused("other/file");
        let blob = sparse.git(&["rev-parse", "HEAD:code"]);
        let stages = [1, 3].map(|stage| format!("100644 {blob} {stage}\tother/theirs\n"));
        index_info(&sparse.worktree, &stages.concat());
        let error = replace().unwrap();
        assert!(error.starts_with("other/theirs is in conflict and "));
        sparse.git(&["reset", "--quiet"]);

        // What is in the worktree counts inside, as without a sparse checkout.
        sparse.write("app/code", "staged\n");
        sparse.git(&["add", "app/code"]);
        sparse.delete("app/code");
        assert_eq!(replace(), None);
    }
}

#[test]
fn patterns_that_cannot_be_read_are_an_error() {
    let sparse = Sparse::new(MODES[0]);
    let patterns = sparse.git(&[
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        PATTERNS,
    ]);
    let patterns = Path::new(&patterns);
    let error = || sparse.open().uncommitted().unwrap_err().to_string();
    fs::remove_file(patterns).unwrap();
    fs::create_dir(patterns).unwrap();
    assert!(error().ends_with("sparse-checkout: it is not a file"));
    fs::remove_dir(patterns).unwrap();
    let made = crate::system::spawn::output(Command::new("mkfifo").arg(patterns)).unwrap();
    assert!(made.status.success());
    assert!(error().ends_with("sparse-checkout: it is not a file"));

    let info = patterns.parent().unwrap();
    fs::remove_dir_all(info).unwrap();
    fs::write(info, "").unwrap();
    assert!(error().starts_with("could not use "), "{}", error());
}

#[test]
fn what_a_crash_left_beside_the_index_does_not_matter() {
    let sparse = Sparse::new(MODES[0]);
    // Something has to be changed in the copy.
    sparse.git(&["read-tree", "--empty"]);
    sparse.git(&["read-tree", "HEAD"]);
    for name in ["own", "own.lock", "paths"] {
        let left = sparse.home.path().join("index").with_extension(name);
        fs::write(left, "from before the crash").unwrap();
    }
    assert_eq!(sparse.changes(), NONE);
}

/// Changes the index of the worktree `dir` as `lines` say.
pub(super) fn index_info(dir: &Path, lines: &str) {
    let input = dir.with_extension("input");
    fs::write(&input, lines).unwrap();
    let input = File::open(input).unwrap();
    let change = crate::repository::git::git(dir, ["update-index", "--index-info"]);
    change.input(input).run().unwrap();
}

#[test]
fn patterns_that_change_or_are_turned_off_count_as_they_are_now() {
    for mode in MODES {
        let sparse = Sparse::new(mode);
        // The same index is filled again, as during a conversation.
        let git = sparse.open();
        let differing = || {
            git.read("HEAD").unwrap();
            git.paths_that_differ("HEAD").unwrap().tracked
        };
        assert_eq!(differing(), NONE);
        sparse.write("other/file", "mine\n");
        sparse.git(&["config", "sparse.expectFilesOutsideOfPatterns", "true"]);
        assert_eq!(differing(), ["other/file"]);
        sparse.delete("other/file");
        assert_eq!(differing(), NONE);

        sparse.git(&["config", "--worktree", "core.sparseCheckout", "false"]);
        assert_eq!(differing(), ["other/file"]);
        assert_eq!(sparse.changes(), [" D other/file"]);
        sparse.git(&["config", "--worktree", "core.sparseCheckout", "true"]);
        let patterns = sparse.git(&[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            PATTERNS,
        ]);
        fs::write(&patterns, "/*\n").unwrap();
        assert_eq!(sparse.changes(), [" D other/file"]);
        // With no file inside, Git prints none, and says so with its status.
        fs::write(&patterns, "/none\n").unwrap();
        for path in ["code", "app/code"] {
            sparse.delete(path);
        }
        assert_eq!(sparse.changes(), NONE);
    }
}

/// Git prints the path of a file as it is, and a name can be one that no file can have here.
#[test]
fn a_file_with_an_unusual_name_outside_the_patterns_is_no_change() {
    let long = "x".repeat(300);
    let names = [
        &b"other/a\nrm 'b"[..],
        b"other/it's",
        b"other/ \xff",
        &[b"other/", long.as_bytes()].concat(),
    ];
    for mode in MODES {
        let sparse = Sparse::with(mode, |repo| {
            repo.write("app/line\nbreak", "x\n");
            repo.git(&["add", "--all"]);
            let blob = repo.git(&["rev-parse", ":code"]);
            let entries = names.map(|name| format!("100644 {blob}\t{}\n", quoted(name)));
            index_info(repo.path(), &entries.concat());
        });
        assert_eq!(sparse.changes(), NONE);

        sparse.delete("app/line\nbreak");
        let changes = sparse.open().uncommitted().unwrap().changes;
        assert_eq!(changes, [" D app/line\nbreak"]);
    }
}

/// `name` as Git reads it in quotes, with each byte as a number.
fn quoted(name: &[u8]) -> String {
    let bytes: Vec<_> = name.iter().map(|byte| format!("\\{byte:03o}")).collect();
    format!("\"{}\"", bytes.concat())
}

#[test]
fn what_is_in_the_place_of_a_directory_outside_the_patterns_is_a_change() {
    for mode in MODES {
        let sparse = Sparse::new(mode);
        let other = sparse.worktree.join("other");
        sparse.write("other", "a file\n");
        assert_eq!(sparse.changes(), ["?? other"]);
        sparse.delete("other");

        // Behind it, there is a file with this name.
        symlink("app", &other).unwrap();
        assert_eq!(sparse.changes(), ["?? other"]);
        sparse.delete("other");

        // Nobody can tell what is behind it.
        symlink("other", &other).unwrap();
        let error = sparse.open().uncommitted().unwrap_err().to_string();
        assert!(error.starts_with("could not use "), "{error}");
        assert!(error.contains("other/file"), "{error}");
    }
}

/// Git reads only a file that is as new as the index, which the copy of the index must not hide.
#[test]
fn a_change_within_the_second_of_the_index_is_seen() {
    let sparse = Sparse::new(MODES[0]);
    let file = sparse.worktree.join("code");
    let index = sparse.git(&["rev-parse", "--path-format=absolute", "--git-path", "index"]);
    // Until all three are in the same second.
    let second = loop {
        sparse.write("code", "x\n");
        let before = fs::metadata(&file).unwrap().ctime();
        sparse.git(&["update-index", "--refresh"]);
        sparse.write("code", "y\n");
        let index = fs::metadata(&index).unwrap().mtime();
        let after = fs::metadata(&file).unwrap().ctime();
        if (before, index) == (after, before) {
            break before;
        }
    };
    let probe = sparse.home.path().join("probe");
    while {
        fs::write(&probe, "").unwrap();
        fs::metadata(&probe).unwrap().mtime() <= second
    } {
        sleep(Duration::from_millis(10));
    }

    assert_eq!(sparse.open().uncommitted().unwrap().changes, [" M code"]);
}

#[test]
fn a_conversation_sees_only_what_changed_in_a_sparse_checkout() {
    for mode in MODES {
        let sparse = Sparse::new(mode);
        let home = sparse.home.path();
        sparse.write("app/left", "from before\n");
        let git = sparse.open();
        let base = git.head().unwrap();
        let (bases, left_out) = (Bases::default(), LeftOut::default());
        let mut changes = Changes::open(git, base, bases, left_out, home.join("objects")).unwrap();

        assert_eq!(changes.compare("task").unwrap(), Compared::Untouched);
        assert_eq!(changes.since(None).unwrap().1.unwrap().total, 0);

        sparse.write("other/file", "mine\n");
        assert_eq!(changes.compare("task").unwrap(), Compared::Changed);
        sparse.delete("other/file");
        assert_eq!(changes.compare("task").unwrap(), Compared::Untouched);
        sparse.delete("app/left");
        assert_eq!(changes.compare("task").unwrap(), Compared::Changed);
    }
}

/// As for a gate before the agent ends, whose git gets its input in another way.
#[test]
fn a_sparse_checkout_is_compared_also_in_a_process_group() {
    let sparse = Sparse::new(MODES[0]);
    let git = sparse.open();
    let group = rustix::process::getpgrp().as_raw_nonzero().get();
    let group = group.cast_unsigned();
    let group = (crate::system::supervisor::Joining::of(group), group);
    crate::system::supervisor::git_group::in_group(group, sparse.home.path(), || {
        git.read("HEAD").unwrap();
        assert_eq!(git.paths_that_differ("HEAD").unwrap().tracked, NONE);
    });
}

/// As when the task gets newer changes of the tasks that it is built on.
#[test]
fn the_branch_of_a_sparse_checkout_moves_on() {
    for mode in MODES {
        let sparse = Sparse::new(mode);
        sparse.repo.git(&["switch", "--quiet", "--create", "newer"]);
        for path in ["app/code", "other/file", "other/new"] {
            sparse.repo.write(path, "newer\n");
        }
        let newer = sparse.repo.commit("newer");

        // The merge would overwrite this.
        sparse.write("other/file", "mine\n");
        sparse.open().move_to(&newer).unwrap_err();
        let file = sparse.worktree.join("other/file");
        assert_eq!(fs::read_to_string(&file).unwrap(), "mine\n");
        sparse.git(&["add", "--sparse", "other/file"]);
        sparse.delete("other/file");
        let is_refused = || {
            let error = sparse.open().move_to(&newer).unwrap_err().to_string();
            error.starts_with("a change of other/file is staged")
        };
        assert!(is_refused());
        sparse.git(&["reset", "--quiet"]);

        sparse.open().move_to(&newer).unwrap();

        assert_eq!(sparse.git(&["rev-parse", "HEAD"]), newer);
        let code = fs::read_to_string(sparse.worktree.join("app/code")).unwrap();
        assert_eq!(code, "newer\n");
        assert!(!file.exists());
        assert_eq!(sparse.changes(), NONE);
        assert_eq!(sparse.git(&["status", "--porcelain"]), "");
    }
}

/// Git wants a changed `.gitmodules` to be staged before a submodule goes.
#[test]
fn a_sparse_checkout_with_submodules_is_compared_and_committed() {
    let fixture = Fixture::new();
    let repo = &fixture.repo;
    repo.write("app/code", "x\n").write("other/file", "x\n");
    repo.commit("more code");
    repo.git(&[
        "sparse-checkout",
        "set",
        "--cone",
        "--skip-checks",
        "app",
        "sub",
    ]);
    assert!(!repo.path().join("other").exists());
    assert_eq!(fixture.changes(), NONE);
    let matches = || {
        let mut git = fixture.git();
        git.remember_submodules().unwrap();
        let matches = git.ensure_matches(&repo.head(), &LeftOut::default());
        matches.map_err(|error| error.to_string())
    };
    assert_eq!(matches(), Ok(()));

    let modules = fs::read_to_string(repo.path().join(".gitmodules")).unwrap();
    repo.write(".gitmodules", modules + "# changed\n");
    assert_eq!(fixture.changes(), [" M .gitmodules"]);
    fixture.commit();
    assert_eq!(fixture.changes(), NONE);
    assert_eq!(matches(), Ok(()));

    repo.git(&["sparse-checkout", "set", "--no-cone", "/*", "!/sub"]);
    // Git leaves one that is filled in.
    assert!(repo.path().join("sub/file").exists());
    repo.write("sub/file", "y\n");
    assert_eq!(fixture.changes(), [" M sub/file"]);
    fs::remove_dir_all(repo.path().join("sub")).unwrap();
    assert_eq!(fixture.changes(), NONE);
    // With cone mode, everything at the root is inside, also a submodule.
    repo.git(&["sparse-checkout", "set", "--cone", "app"]);
    let _ = fs::remove_dir(repo.path().join("sub"));
    assert_eq!(fixture.changes(), [" D sub"]);
    repo.git(&["sparse-checkout", "disable"]);
    assert_eq!(fixture.changes(), [" D sub"]);
}

#[test]
fn only_a_tracked_file_outside_the_patterns_is_explained() {
    for mode in MODES {
        let sparse = Sparse::new(mode);
        let git = sparse.open();
        let why = |changes: &[&str]| {
            let changes: Vec<_> = changes.iter().map(|&it| it.to_owned()).collect();
            git.why_not_committed(&changes)
        };
        assert_eq!(why(&[" M code", "?? app/new", "?? other/new"]), "");
        let explained = why(&[" M code", " M other/file"]);
        let says = "\nother/file is outside the patterns of the sparse checkout";
        assert!(explained.starts_with(says), "{explained}");
        // Each needs a git of its own, so only those that an error names are looked at.
        let mut many = [" M code"; MAX_LISTED];
        many[MAX_LISTED - 1] = " M other/file";
        assert_eq!(why(&many), explained);
        assert_eq!(why(&[&[" M code"][..], &many].concat()), "");
        let patterns = sparse.git(&[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            PATTERNS,
        ]);
        fs::remove_file(patterns).unwrap();
        assert_eq!(why(&[" M other/file"]), "");
    }
}
