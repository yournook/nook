use std::fmt::Write as _;
use std::fs;

use super::super::PATTERNS;
use super::super::tests::{MODES, NONE, Sparse, index_info};
use nook_test_support::{TempHome, TestRepo};

use super::*;
use crate::repository::git::git;
use crate::repository::prepared::made::LeftOut;

/// Lines of which each side of a merge can change its own.
const LINES: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";

impl Sparse {
    /// With `other/both`, `other/gone`, and `other/dir/file`, and a commit on another branch that
    /// changes, adds, and deletes files outside the patterns, and has a file in the place of a
    /// directory. The branch of the worktree has another change of `other/both`. Returns also that
    /// commit.
    fn with_theirs(mode: &[&str]) -> (Self, String) {
        let begins = ["sparse with theirs", &mode.join(" ")];
        let (home, _) = TempHome::copy_of(&begins, || Self::fill_with_theirs(mode).home);
        let sparse = Self::in_home(home);
        // It has the branch `theirs`.
        let theirs = sparse.repo.head();
        (sparse, theirs)
    }

    fn fill_with_theirs(mode: &[&str]) -> Self {
        let sparse = Self::with(mode, |repo| {
            repo.write("other/both", LINES).write("other/gone", "x\n");
            repo.write("other/dir/file", "x\n");
            repo.git(&["add", "--all"]);
        });
        let repo = &sparse.repo;
        repo.git(&["switch", "--quiet", "--create", "theirs"]);
        repo.write("other/both", LINES.replace('1', "theirs"));
        repo.write("other/file", "theirs\n");
        repo.write("other/new", "theirs\n");
        repo.delete("other/gone").delete("other/dir/file");
        let _ = fs::remove_dir(repo.path().join("other/dir"));
        repo.write("other/dir", "theirs\n").commit("theirs");
        sparse.commit_outside("other/both", &LINES.replace('9', "ours"));
        sparse
    }

    /// Stages `content` for the file at `path`, which is not in the worktree then.
    fn stage(&self, path: &str, content: &str) {
        self.write(path, content);
        self.git(&["add", "--sparse", path]);
        self.delete(path);
    }

    fn unstage_new(&self, path: &str) {
        self.git(&["rm", "--quiet", "--cached", "--sparse", path]);
    }

    fn commit_outside(&self, path: &str, content: &str) {
        self.stage(path, content);
        self.git(&["commit", "--quiet", "--message", "outside"]);
    }

    /// Merges `commit`, and leaves it without a commit.
    fn merge(&self, commit: &str) {
        let merge = ["merge", "--quiet", "--no-ff", "--no-commit", commit];
        // It ends with 1 if there is a conflict.
        git(&self.worktree, merge).find().unwrap();
        assert!(self.path_of("MERGE_HEAD").exists());
    }

    /// Where the Git directory of the worktree has `name`.
    fn path_of(&self, name: &str) -> std::path::PathBuf {
        let path = ["rev-parse", "--path-format=absolute", "--git-path", name];
        self.git(&path).into()
    }

    /// Commits as Nook does, or returns why not.
    fn commit_expected(&self, expected: &Expected) -> Result<(), String> {
        let git = self.open();
        let read = git.read_to_replace(expected);
        let index = self.home.path().join("index");
        assert!(!index.with_extension("own").exists());
        read.map_err(|error| error.to_string())?;
        git.add_changes(&LeftOut::default()).unwrap();
        let commit = ["commit", "--quiet", "--allow-empty", "--message", "nook"];
        git.git(commit).run().unwrap();
        git.publish_index().unwrap();
        Ok(())
    }

    fn committed(&self, path: &str) -> String {
        self.git(&["show", &format!("HEAD:{path}")])
    }

    fn files(&self, commit: &str) -> String {
        self.git(&["ls-tree", "-r", "--name-only", commit])
    }

    fn status(&self) -> String {
        self.git(&["status", "--porcelain"])
    }
}

fn asked(commit: &str) -> Expected {
    Expected {
        merges: vec!["c0ffee".to_owned(), commit.to_owned()],
    }
}

#[test]
fn what_a_merge_that_nook_asked_for_staged_is_in_the_commit() {
    for mode in MODES {
        for is_there in [false, true] {
            let (sparse, theirs) = Sparse::with_theirs(mode);
            let head = sparse.git(&["rev-parse", "HEAD"]);
            sparse.merge(&theirs);
            assert!(!sparse.worktree.join("other").exists());
            if is_there {
                // As an agent does that looks at what was merged.
                sparse.write("other/file", "theirs\n");
            }

            sparse.commit_expected(&asked(&theirs)).unwrap();

            let parents = sparse.git(&["log", "-1", "--format=%P"]);
            assert_eq!(parents, format!("{head} {theirs}"));
            assert_eq!(sparse.files("HEAD"), sparse.files(&theirs));
            for path in ["other/file", "other/new", "other/dir"] {
                assert_eq!(sparse.committed(path), "theirs", "{path}");
            }
            let both = LINES.replace('1', "theirs").replace('9', "ours");
            assert_eq!(sparse.committed("other/both"), both.trim_end());
            assert_eq!(sparse.changes(), NONE);
            assert_eq!(sparse.status(), "");
        }
    }
}

/// The commit would have both parents, and take the changes of one of them back.
#[test]
fn a_merge_that_nook_did_not_ask_for_is_not_committed() {
    for mode in MODES {
        for is_there in [false, true] {
            let (sparse, theirs) = Sparse::with_theirs(mode);
            sparse.merge(&theirs);
            if is_there {
                let both = LINES.replace('1', "theirs").replace('9', "ours");
                sparse.write("other/both", &both);
            }

            let refused = |expected: &Expected| {
                let error = sparse.commit_expected(expected).unwrap_err();
                let says = "a change of other/both is staged but not committed";
                assert!(error.starts_with(says), "{error}");
                assert!(error.ends_with("git merge --abort"), "{error}");
            };
            refused(&asked("c0de"));
            // Nook asked only for one of the two.
            let another = sparse.git(&["rev-parse", &format!("{theirs}^")]);
            let merge_head = sparse.path_of("MERGE_HEAD");
            fs::write(&merge_head, format!("{theirs}\n{another}\n")).unwrap();
            refused(&asked(&theirs));
            fs::write(&merge_head, format!("{theirs}\n")).unwrap();

            // As the error says.
            sparse.git(&["commit", "--quiet", "--message", "merged"]);
            assert_eq!(sparse.committed("other/file"), "theirs");
            sparse.commit_expected(&Expected::default()).unwrap();
            assert_eq!(sparse.changes(), NONE);
        }
    }
}

#[test]
fn something_else_that_is_staged_during_the_merge_stops_the_commit() {
    for mode in MODES {
        let (sparse, theirs) = Sparse::with_theirs(mode);
        sparse.merge(&theirs);
        // Neither side has these, and the merge of both does not either.
        for path in ["other/both", "other/file", "other/mine"] {
            let before = sparse.git(&["ls-files", "--stage", path]);
            sparse.stage(path, "mine\n");
            let error = sparse.commit_expected(&asked(&theirs)).unwrap_err();
            let says = format!("a change of {path} is staged but not committed");
            assert!(error.starts_with(&says), "{error}");
            if before.is_empty() {
                sparse.unstage_new(path);
            } else {
                index_info(&sparse.worktree, &(before + "\n"));
            }
        }
        // This is as in `HEAD` then, so nothing is lost.
        sparse.unstage_new("other/new");
        sparse.commit_expected(&asked(&theirs)).unwrap();
        assert!(!sparse.files("HEAD").contains("other/new"));
        assert_eq!(sparse.committed("other/file"), "theirs");
    }
}

#[test]
fn a_conflict_outside_the_patterns_stops_the_commit_until_somebody_solved_it() {
    for mode in MODES {
        let (sparse, theirs) = Sparse::with_theirs(mode);
        sparse.commit_outside("other/file", "ours\n");
        sparse.merge(&theirs);
        let expected = asked(&theirs);
        for is_there in [true, false] {
            // Whether Git writes the file depends on its version.
            sparse.write("other/file", "in conflict\n");
            if !is_there {
                sparse.delete("other/file");
            }
            let error = sparse.commit_expected(&expected).unwrap_err();
            let says = "other/file is in conflict and outside the patterns";
            assert!(error.starts_with(says), "{error}");
        }

        // This is what Git makes of the file, but it is no result of the merge.
        let made = ["merge-tree", "--write-tree", "--no-messages", "HEAD"];
        let made = git(&sparse.worktree, made).args([&theirs]).output();
        let made = String::from_utf8(made.unwrap().stdout).unwrap();
        let tree = made.lines().next().unwrap();
        let solve = |tree: &str| {
            let blob = sparse.git(&["rev-parse", &format!("{tree}:other/file")]);
            let none = "0".repeat(blob.len());
            let lines = format!("0 {none}\tother/file\n100644 {blob} 0\tother/file\n");
            index_info(&sparse.worktree, &lines);
        };
        solve(tree);
        let error = sparse.commit_expected(&expected).unwrap_err();
        let says = "a change of other/file is staged";
        assert!(error.starts_with(says), "{error}");

        solve(&theirs);
        sparse.commit_expected(&expected).unwrap();
        assert_eq!(sparse.committed("other/file"), "theirs");
    }
}

/// To see whether a commit would work.
#[test]
fn the_files_that_are_kept_during_a_merge_have_what_it_staged() {
    for mode in MODES {
        let (sparse, theirs) = Sparse::with_theirs(mode);
        sparse.merge(&theirs);
        sparse.write("code", "mine\n");
        let own = sparse.path_of("index");
        let state = || {
            let objects = sparse.repo.git(&["count-objects", "-v"]);
            (fs::read(&own).unwrap(), objects)
        };
        let before = state();
        let mut git = sparse.open();
        let mut differ = |from: &str, to_commit: Option<&Expected>| {
            let objects = sparse.home.path().join("objects");
            let files = git.keep_files(objects.clone(), &LeftOut::default(), to_commit);
            assert_eq!(objects.exists(), files.is_ok());
            let files = files.map_err(|error| error.to_string())?;
            let differs = ["diff-tree", "-r", "--name-only", from, &files];
            Ok::<_, String>(git.git(differs).text().unwrap())
        };

        let kept = differ(&theirs, Some(&asked(&theirs)));
        assert_eq!(kept.unwrap(), "code\nother/both\n");
        // A commit would fail for this reason too.
        let error = differ("HEAD", Some(&Expected::default())).unwrap_err();
        let says = "a change of other/both is staged but not committed";
        assert!(error.starts_with(says), "{error}");
        // To compare the files, nothing that is staged matters.
        assert_eq!(differ("HEAD", None).unwrap(), "code\n");
        assert_eq!(state(), before);
    }
}

#[test]
fn only_an_expected_merge_in_a_sparse_checkout_waits_for_a_commit() {
    for mode in MODES {
        let (sparse, theirs) = Sparse::with_theirs(mode);
        let is_new = |expected: &Expected, before: Option<&Merging>| {
            let is_new = sparse.open().has_new_merge(expected, before);
            is_new.unwrap()
        };
        assert!(!is_new(&asked(&theirs), None));
        sparse.merge(&theirs);
        assert!(is_new(&asked(&theirs), None));
        assert!(!is_new(&asked("c0de"), None));

        // The next agent finds it.
        let before = sparse.open().merge_to_commit().unwrap();
        assert!(!is_new(&asked(&theirs), before.as_ref()));
        sparse.stage("other/same", "mine\n");
        assert!(is_new(&asked(&theirs), before.as_ref()));
        // The same is staged for another merge.
        sparse.unstage_new("other/same");
        assert!(!is_new(&asked(&theirs), before.as_ref()));
        let another = sparse.git(&["rev-parse", "HEAD"]);
        fs::write(sparse.path_of("MERGE_HEAD"), format!("{another}\n")).unwrap();
        assert!(is_new(&asked(&another), before.as_ref()));

        fs::remove_file(sparse.path_of(PATTERNS)).unwrap();
        assert!(!is_new(&asked(&another), None));
    }
}

/// Git can merge the bases of the two sides only where it finds no submodule, and where `HEAD` is
/// none of the repository, if files are missing for that.
#[test]
fn a_merge_with_several_bases_is_committed_in_a_partial_clone() {
    let home = TempHome::new();
    let origin = TestRepo::init(home.path().join("origin"));
    origin.git(&["config", "uploadpack.allowFilter", "true"]);
    origin.git(&["config", "uploadpack.allowAnySHA1InWant", "true"]);
    let commit = |parents: &[&str], changed: &[(char, &str)]| {
        let content = changed
            .iter()
            .fold(LINES.to_owned(), |content, (line, to)| {
                content.replace(*line, to)
            });
        origin.write("app/code", "x\n").write("other/file", content);
        origin.git(&["add", "--all"]);
        let tree = origin.git(&["write-tree"]);
        let parents = parents.iter().flat_map(|parent| ["-p", *parent]);
        let mut commit = vec!["commit-tree", "-m", "a commit", &tree];
        commit.extend(parents);
        let commit = origin.git(&commit);
        origin.git(&["update-ref", &format!("refs/heads/at-{commit}"), &commit]);
        commit
    };
    let [one, two, three, four] = [('1', "one"), ('3', "two"), ('5', "three"), ('7', "four")];
    let base = commit(&[], &[]);
    let first = commit(&[&base], &[one]);
    let second = commit(&[&base], &[two]);
    // Each has something of its own that is not in what it merges.
    let third = commit(&[&first, &second], &[one, two, three]);
    let fourth = commit(&[&second, &first], &[one, two, four]);
    let all = [one, two, three, four];
    let ours = commit(&[&third, &fourth], &all);
    let theirs = commit(&[&third, &fourth], &[&all[..], &[('9', "theirs")]].concat());
    let worktree = home.path().join("worktree");
    let url = format!("file://{}", origin.path().display());
    let clone = ["clone", "--quiet", "--no-checkout", "--filter=blob:none"];
    let to = worktree.to_str().unwrap();
    origin.git(&[&clone[..], &[&url, to]].concat());
    let in_clone = |args: &[&str]| nook_test_support::git(&worktree, args);
    in_clone(MODES[0]);
    in_clone(&["checkout", "--quiet", "--detach", &ours]);
    // What an agent leaves that merged, without what Git fetched for it.
    in_clone(&["read-tree", &theirs]);
    let merge_head = worktree.join(".git/MERGE_HEAD");
    fs::write(merge_head, format!("{theirs}\n")).unwrap();

    let git = TaskGit::open(&worktree, home.path().join("index")).unwrap();
    git.read_to_replace(&asked(&theirs)).unwrap();

    let entry = git.git(["ls-files", "--stage", "other/file"]).text();
    let blob = origin.git(&["rev-parse", &format!("{theirs}:other/file")]);
    assert!(entry.unwrap().contains(&blob));
}

/// Changes the file at a path outside the patterns so that `git status` shows it with `letters`.
fn change(sparse: &Sparse, letters: &str, path: &str) {
    match letters {
        " M" => sparse.write(path, "mine\n"),
        "MM" | "AM" => {
            sparse.stage(path, "staged\n");
            sparse.write(path, "mine\n");
        }
        "M " | "A " => sparse.stage(path, "mine\n"),
        "D " => sparse.unstage_new(path),
        _ => {
            let stages: &[u8] = match letters {
                "UU" => &[1, 2, 3],
                "AA" => &[2, 3],
                "DD" => &[1],
                other => panic!("{other}"),
            };
            let blob = sparse.git(&["rev-parse", "HEAD:code"]);
            let mut lines = format!("0 {}\t{path}\n", "0".repeat(blob.len()));
            for stage in stages {
                let _ = writeln!(lines, "100644 {blob} {stage}\t{path}");
            }
            index_info(&sparse.worktree, &lines);
        }
    }
}

/// Does what the error says, and looks whether the change is in the commit then.
#[test]
fn what_an_error_advises_brings_the_change_into_a_commit() {
    for mode in MODES {
        for (letters, path, content) in [
            (" M", "other/file", Some("mine")),
            ("MM", "other/file", Some("mine")),
            ("AM", "other/mine", Some("mine")),
            ("M ", "other/file", Some("mine")),
            ("A ", "other/mine", Some("mine")),
            ("D ", "other/file", None),
            ("UU", "other/file", Some("solved")),
            ("AA", "other/mine", Some("solved")),
            ("DD", "other/file", Some("solved")),
        ] {
            let sparse = Sparse::new(mode);
            change(&sparse, letters, path);
            let git = sparse.open();
            let found = git.uncommitted().unwrap().changes;
            let entry = format!("{letters} {path}");
            assert!(found.contains(&entry), "{letters}: {found:?}");

            let why = git.why_not_committed(&[entry]);

            assert!(why.starts_with('\n') && why.contains(path), "{why}");
            assert!(!sparse.home.path().join("index.own").exists());
            if why.contains("write the file as it should be") {
                sparse.write(path, "solved\n");
            }
            if why.contains("git add --sparse") {
                sparse.git(&["add", "--sparse", path]);
            }
            assert!(why.contains("git commit"), "{why}");
            sparse.git(&["commit", "--quiet", "--message", "as advised"]);
            match content {
                Some(content) => assert_eq!(sparse.committed(path), content, "{letters}"),
                None => assert!(!sparse.files("HEAD").contains(path), "{letters}"),
            }
            sparse.commit_expected(&Expected::default()).unwrap();
            assert_eq!(sparse.changes(), NONE, "{letters}");
        }
    }
}

/// The other half of the advice, for a change that nobody needs.
#[test]
fn what_an_error_advises_gives_a_change_up() {
    for mode in MODES {
        for (letters, path) in [
            (" M", "other/file"),
            ("M ", "other/file"),
            ("A ", "other/mine"),
            ("D ", "other/file"),
        ] {
            let sparse = Sparse::new(mode);
            change(&sparse, letters, path);

            let why = sparse
                .open()
                .why_not_committed(&[format!("{letters} {path}")]);

            if why.contains("or delete it") {
                sparse.delete(path);
            } else {
                assert!(why.ends_with("or give it up with git reset"), "{why}");
                sparse.git(&["reset", "--quiet"]);
            }
            assert_eq!(sparse.changes(), NONE, "{letters}");
            sparse.commit_expected(&Expected::default()).unwrap();
            assert_eq!(sparse.committed("other/file"), "x", "{letters}");
        }
    }
}

/// The branch and the files are at the new commit then, and the index is from before.
#[test]
fn a_move_that_a_daemon_did_not_finish_is_finished_for_files_outside_too() {
    for mode in MODES {
        for staged in ["", "other/mine", "other/file"] {
            let sparse = Sparse::new(mode);
            let repo = &sparse.repo;
            repo.git(&["switch", "--quiet", "--create", "newer"]);
            for path in ["app/code", "other/file", "other/new"] {
                repo.write(path, "newer\n");
            }
            let newer = repo.commit("newer");
            let in_the_way = sparse.path_of("nook-index");
            fs::create_dir(&in_the_way).unwrap();
            sparse.open().move_to(&newer).unwrap_err();
            fs::remove_dir(&in_the_way).unwrap();
            let status = sparse.status();
            assert!(status.contains("M  other/file"), "{status}");
            if !staged.is_empty() {
                sparse.stage(staged, "mine\n");
            }

            let own = sparse.path_of("index");
            let before = fs::read(&own).unwrap();
            let opened = TaskGit::open(&sparse.worktree, sparse.home.path().join("index"));

            assert!(!sparse.home.path().join("index.own").exists());
            if staged == "other/file" {
                // Nobody can tell what is to become of it.
                opened.unwrap_err();
                assert!(fs::read(&own).unwrap() == before);
                continue;
            }
            opened.unwrap();
            if staged.is_empty() {
                assert_eq!(sparse.status(), "");
                assert_eq!(sparse.changes(), NONE);
                sparse.commit_expected(&Expected::default()).unwrap();
                assert_eq!(sparse.committed("other/file"), "newer");
            } else {
                assert_eq!(sparse.status(), format!("A  {staged}"));
            }
        }
    }
}

/// The index is up to date then, so what looks like the old one is from somebody.
#[test]
fn what_is_staged_after_a_move_as_it_was_before_is_not_lost() {
    for mode in MODES {
        let sparse = Sparse::new(mode);
        let repo = &sparse.repo;
        repo.git(&["switch", "--quiet", "--create", "newer"]);
        let newer = repo.write("other/new", "newer\n").commit("newer");
        sparse.open().move_to(&newer).unwrap();

        sparse.unstage_new("other/new");

        let error = sparse.commit_expected(&Expected::default()).unwrap_err();
        assert!(error.starts_with("a change of other/new "), "{error}");
        assert_eq!(sparse.status(), "D  other/new");
    }
}
