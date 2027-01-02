use std::fs;
use std::io::Read as _;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use nook_test_support::{APPLE_DOUBLE, DS_STORE};

use super::super::fixture::{ALLOW_FILES, Fixture, SUBMODULES};
use crate::repository::bases::Bases;
use crate::repository::changes::{Changes, Compared};
use crate::repository::commits;
use crate::repository::prepared::made::LeftOut;
use crate::repository::task_git::TaskGit;
use crate::repository::task_git::sparse::staged::Expected;
use crate::system::error::describe;

fn add(fixture: &Fixture, path: &str) {
    let library = fixture.home.path().join("inner");
    let add = ["--literal-pathspecs", "submodule", "--quiet", "add"];
    let to = ["--force", library.to_str().unwrap(), path];
    fixture.repo.git(&[&ALLOW_FILES[..], &add, &to].concat());
    fixture.repo.commit("add a submodule");
    fixture.use_filter(path);
}

#[test]
fn a_directory_that_nobody_can_look_at_is_not_taken_for_one_that_is_gone() {
    let fixture = Fixture::new();
    let git = fixture.git();
    let at = |path: &str| git.directory_at(path.as_ref());
    assert!(at("sub").unwrap().is_some());
    for gone in ["none", "sub/none", "code"] {
        assert_eq!(at(gone).unwrap(), None, "{gone}");
    }
    assert!(at(&"x".repeat(1000)).is_err());
}

#[test]
fn what_git_has_staged_for_a_submodule_stays() {
    let fixture = Fixture::new();
    let git = fixture.git();
    git.read("HEAD").unwrap();
    let hidden = git.hide_submodules().unwrap();
    assert_eq!(hidden.len(), 1);
    let commit = "c0de".repeat(10);
    git.set_entries([format!("160000,{commit},sub")]).unwrap();

    git.show_submodules(&hidden).unwrap();

    let entries = git.git(["ls-files", "--stage", "sub"]).text().unwrap();
    assert!(
        entries.starts_with(&format!("160000 {commit} ")),
        "{entries}"
    );
}

#[test]
fn a_commit_has_what_is_now_in_the_place_of_a_submodule() {
    let fixture = Fixture::new();
    let repo = &fixture.repo;
    let mode = || {
        fixture.commit();
        let entry = fixture.committed("sub");
        entry.split(' ').next().unwrap().to_owned()
    };
    assert_eq!(mode(), "160000");
    // Beside it, because `.git` in there has a relative path.
    let (sub, aside) = (repo.path().join("sub"), repo.path().join("aside"));
    repo.write(".git/info/exclude", "aside\n");
    fs::rename(&sub, &aside).unwrap();
    repo.write("sub", "a file\n");
    assert_eq!(mode(), "100644");
    repo.git(&["reset", "--quiet", "HEAD~1"]);
    fixture.has_run();

    fs::remove_file(&sub).unwrap();
    symlink(&aside, &sub).unwrap();
    fs::write(aside.join("file"), "y\n").unwrap();
    assert_eq!(mode(), "120000");
    assert!(!fixture.has_run());
    repo.git(&["reset", "--quiet", "HEAD~1"]);

    fs::remove_file(&sub).unwrap();
    assert_eq!(mode(), "");
    repo.git(&["reset", "--quiet", "HEAD~1"]);

    repo.write("sub/file", "x\n");
    assert_eq!(mode(), "160000");
}

#[test]
fn changes_are_committed_beside_a_submodule_in_an_ignored_directory() {
    let fixture = Fixture::new();
    let repo = &fixture.repo;
    repo.write(".gitignore", "vendor/\nsub\n");
    repo.write("vendor/ignored", "x\n");
    // The first characters mean something in a pathspec.
    let paths = ["vendor/[a] library", ":(top)b*?\\", "!c, d"];
    for path in paths {
        add(&fixture, path);
        repo.write(format!("{path}/file"), "y\n");
    }
    repo.write("code", "changed\n").write("new", "x\n");
    let moved = paths.map(|path| fixture.commit_in(path));
    fixture.has_run();

    fixture.commit();

    assert!(!fixture.has_run());
    let changed = repo.git(&["diff", "--name-only", "-z", "HEAD~1", "HEAD"]);
    let mut changed: Vec<_> = changed.split_terminator('\0').collect();
    changed.sort_unstable();
    let expected = [paths[2], paths[1], "code", "new", paths[0]];
    assert_eq!(changed, expected);
    for (path, commit) in paths.iter().zip(moved) {
        assert_eq!(fixture.committed(path), format!("160000 {commit}"));
    }
}

#[test]
fn a_file_that_macos_writes_into_a_submodule_is_no_change() {
    let fixture = Fixture::new();
    let (repo, left_out) = (&fixture.repo, LeftOut::default());
    repo.write("sub/.DS_Store", DS_STORE)
        .write("sub/inner/._file", APPLE_DOUBLE);
    fixture
        .git()
        .ensure_matches(&repo.head(), &left_out)
        .unwrap();
    repo.write("sub/new", "x\n");
    let found = fixture.git().ensure_matches(&repo.head(), &left_out);
    let found = describe(&found.unwrap_err());
    assert!(found.ends_with(":\n?? sub/new"), "{found}");
}

#[test]
fn a_submodule_outside_a_sparse_checkout_stays_as_it_is() {
    let fixture = Fixture::new();
    let repo = &fixture.repo;
    add(&fixture, "libs/one");
    add(&fixture, "libs/two");
    repo.write("app/code", "x\n")
        .write("other/file", "x\n")
        .commit("more code");
    let before = ["libs/one", "libs/two"].map(|path| fixture.committed(path));
    repo.git(&["sparse-checkout", "set", "--skip-checks", "app", "sub"]);
    let libs = repo.path().join("libs");
    fs::remove_dir_all(libs.join("one")).unwrap();
    assert!(libs.join("two/file").exists());
    fixture.commit_in("libs/two");
    repo.write("libs/two/file", "y\n").write("sub/file", "y\n");
    repo.write("app/code", "changed\n");
    let moved = fixture.commit_in("sub");
    fixture.has_run();

    fixture.commit();

    assert!(!fixture.has_run());
    let changed = repo.git(&["diff", "--name-only", "HEAD~1", "HEAD"]);
    assert_eq!(changed, "app/code\nsub");
    assert_eq!(fixture.committed("sub"), format!("160000 {moved}"));
    let after = ["libs/one", "libs/two"].map(|path| fixture.committed(path));
    assert_eq!(after, before);

    fs::remove_dir_all(repo.path().join("sub")).unwrap();
    fixture.commit();
    assert_eq!(fixture.committed("sub"), "");
    let after = ["libs/one", "libs/two"].map(|path| fixture.committed(path));
    assert_eq!(after, before);
}

/// These settings are for what a person sees, but `git add` follows them too.
#[test]
fn a_commit_in_a_submodule_that_git_ignores_is_committed() {
    let settings: [&[&str]; 3] = [
        &["--file", ".gitmodules", "submodule.sub.ignore", "all"],
        &["submodule.sub.ignore", "all"],
        &["diff.ignoreSubmodules", "all"],
    ];
    for setting in settings {
        for is_staged in [false, true] {
            let fixture = Fixture::new();
            let repo = &fixture.repo;
            repo.git(&[&["config"], setting].concat());
            fixture.commit();
            let commit = fixture.commit_in("sub");
            if is_staged {
                repo.git(&["update-index", "sub"]);
            }
            fixture.has_run();

            fixture.commit();

            let case = format!("{setting:?}, staged: {is_staged}");
            assert!(!fixture.has_run(), "{case}");
            let committed = fixture.committed("sub");
            assert_eq!(committed, format!("160000 {commit}"), "{case}");
            let left_out = LeftOut::default();
            let mut git = fixture.git();
            git.remember_submodules().unwrap();
            git.ensure_matches(&repo.head(), &left_out).unwrap();
        }
    }
}

#[test]
fn only_a_submodule_that_was_filled_in_is_missing_if_it_is_empty() {
    let fixture = Fixture::new();
    let repo = &fixture.repo;
    let empty = |path: &str| {
        let dir = repo.path().join(path);
        fs::remove_dir_all(&dir).unwrap();
        fs::create_dir(dir).unwrap();
    };
    empty("sub/inner");
    let mut git = fixture.git();
    git.remember_submodules().unwrap();
    assert_eq!(git.filled_in, [PathBuf::from("sub")]);
    let (head, left_out) = (repo.head(), LeftOut::default());
    git.ensure_matches(&head, &left_out).unwrap();

    empty("sub");

    let error = describe(&git.ensure_matches(&head, &left_out).unwrap_err());
    assert!(error.ends_with("\n D sub/"), "{error}");
}

#[test]
fn a_submodule_that_git_ignores_stays_outside_a_sparse_checkout_or_without_a_commit() {
    let fixture = Fixture::new();
    let repo = &fixture.repo;
    let outside = "libs/[a] lib";
    add(&fixture, outside);
    repo.git(&["config", "diff.ignoreSubmodules", "all"]);
    repo.write("app/code", "x\n").commit("more code");
    let before = fixture.committed(outside);
    repo.git(&["sparse-checkout", "set", "--skip-checks", "app", "sub"]);
    fixture.commit_in(outside);
    let moved = fixture.commit_in("sub");
    fixture.has_run();

    fixture.commit();

    assert!(!fixture.has_run());
    assert_eq!(fixture.committed("sub"), format!("160000 {moved}"));
    assert_eq!(fixture.committed(outside), before);

    let head = fixture.git_dir_of("sub").join("HEAD");
    for broken in ["ref: refs/heads/none\n", "broken\n"] {
        fs::write(&head, broken).unwrap();
        fixture.commit();
        let committed = fixture.committed("sub");
        assert_eq!(committed, format!("160000 {moved}"), "{broken}");
    }
}

#[test]
fn a_submodule_behind_a_link_or_a_file_is_deleted() {
    let fixture = Fixture::new();
    let repo = &fixture.repo;
    repo.write(".gitignore", "libs\n").commit("ignore it");
    add(&fixture, "libs/lib");
    let (libs, aside) = (repo.path().join("libs"), fixture.home.path().join("aside"));
    fs::rename(&libs, &aside).unwrap();
    for target in [&aside, &PathBuf::from("nowhere")] {
        symlink(target, &libs).unwrap();
        let deleted = fixture.changes();
        assert!(deleted.contains(&" D libs/lib".to_owned()), "{deleted:?}");

        fixture.commit();

        assert_eq!(fixture.committed("libs/lib"), "");
        assert_eq!(fixture.changes(), [""; 0]);
        repo.git(&["reset", "--quiet", "HEAD~1"]);
        fs::remove_file(&libs).unwrap();
    }
    fs::write(&libs, "a file\n").unwrap();
    assert_eq!(fixture.changes(), [" D libs/lib"]);
    fixture.commit();
    assert_eq!(fixture.committed("libs/lib"), "");
    assert_eq!(fixture.changes(), [""; 0]);
}

#[test]
fn a_submodule_without_a_commit_stays_as_it_is() {
    let fixture = Fixture::new();
    let before = fixture.committed("sub");
    let git_dir = fixture.git_dir_of("sub");
    for head in ["ref: refs/heads/none\n", "broken\n"] {
        fs::write(git_dir.join("HEAD"), head).unwrap();
        fixture.commit();
        assert_eq!(fixture.committed("sub"), before, "{head}");
    }
    assert!(!fixture.has_run());
}

#[test]
fn a_new_or_a_moved_submodule_is_refused_and_no_program_of_it_runs() {
    let fixture = Fixture::new();
    let base = fixture.repo.head();
    let refused = |path: &str| {
        fixture.has_run();
        let git = fixture.git();
        git.read("HEAD").unwrap();
        git.add_changes(&LeftOut::default()).unwrap();
        let error = git.refuse_new_repositories(&base).unwrap_err().to_string();
        let says = format!("{path} is a git repository of its own");
        assert!(error.starts_with(&says), "{error}");
        assert!(!fixture.has_run());
    };
    fixture.repo.git(&["mv", "sub", "moved"]);
    fixture.repo.write("moved/file", "y\n");
    refused("moved");
    fixture.commit();
    assert_eq!(fixture.committed("sub"), "");
    refused("moved");
    fixture.repo.git(&["reset", "--quiet", "--soft", &base]);
    fixture.repo.git(&["mv", "moved", "sub"]);

    add(&fixture, "added");
    fixture.repo.write("added/file", "y\n");
    refused("added");
    fixture.repo.git(&["reset", "--quiet", &base]);
    refused("added");
}

#[test]
fn without_a_repository_in_the_index_the_base_does_not_matter() {
    let fixture = Fixture::new();
    let gone = "1".repeat(40);
    let git = fixture.git();
    git.read("HEAD").unwrap();
    git.refuse_new_repositories("HEAD").unwrap();
    let error = git.refuse_new_repositories(&gone).unwrap_err();
    assert!(!matches!(error, crate::Error::Refused { .. }), "{error}");

    fixture.repo.git(&["rm", "--quiet", "--force", "sub"]);
    fixture.commit();
    let git = fixture.git();
    git.read("HEAD").unwrap();
    git.refuse_new_repositories(&gone).unwrap();
}

#[test]
fn a_submodule_in_a_conflict_is_committed_with_the_commit_that_is_checked_out() {
    let fixture = Fixture::new();
    let repo = &fixture.repo;
    let base = repo.head();
    let commit = fixture.commit_in("sub");
    repo.git(&["switch", "--quiet", "--create", "other"]);
    repo.git(&["commit", "--quiet", "--all", "--message", "one"]);
    repo.git(&["switch", "--quiet", "--create", "task", &base]);
    let detach = ["checkout", "--quiet", "--detach"];
    fixture.in_dir("sub", &[&detach[..], &["HEAD~1"]].concat());
    repo.write("sub/more", "x\n");
    fixture.in_dir("sub", &["add", "more"]);
    let other = fixture.commit_in("sub");
    assert_ne!(commit, other);
    repo.git(&["commit", "--quiet", "--all", "--message", "two"]);
    let merge = ["merge", "--quiet", "other"];
    let merged = crate::repository::git::git(repo.path(), merge)
        .succeeds()
        .unwrap();
    assert!(!merged);
    let staged = repo.git(&["ls-files", "--unmerged", "sub"]);
    assert_eq!(staged.lines().count(), 3, "{staged}");
    repo.write("sub/file", "y\n");
    fixture.in_dir("sub", &[&detach[..], &[&*commit]].concat());
    fixture.has_run();
    let changes = fixture.changes();
    assert!(changes.contains(&"UU sub".to_owned()), "{changes:?}");
    assert!(!fixture.has_run());

    fixture.commit();

    assert!(!fixture.has_run());
    assert_eq!(fixture.committed("sub"), format!("160000 {commit}"));
    repo.write("sub/file", "x\n");
    assert_eq!(fixture.changes(), [""; 0]);
}

/// All steps from the start of an agent to the end of the task, but for what is lost with the
/// worktree.
#[test]
fn no_program_of_a_submodule_runs_in_any_step_of_a_task() {
    for submodule in SUBMODULES {
        let fixture = Fixture::new();
        let (home, repo) = (fixture.home.path(), &fixture.repo);
        let base = repo.head();
        repo.write("code", "changed\n");
        let file = format!("{submodule}/file");
        let silent = |step: &str| assert!(!fixture.has_run(), "{submodule}: {step}");
        fixture.has_run();
        // Git needs the filter for a file whose size is the same, but not its times.
        repo.write(&file, "y\n");

        let mut git = fixture.git();
        git.remember_submodules().unwrap();
        silent("before the agent");

        let open = || {
            let git = TaskGit::open(repo.path(), home.join("changes")).unwrap();
            let (bases, left_out) = (Bases::default(), LeftOut::default());
            Changes::open(git, base.clone(), bases, left_out, home.join("objects")).unwrap()
        };
        let mut changes = open();
        silent("the start of a conversation");
        assert_eq!(changes.compare("main").unwrap(), Compared::Unknown);
        repo.write("new", "x\n");
        let (_, since) = changes.since(None).unwrap();
        assert_eq!(since.unwrap().total, 1);
        assert_eq!(changes.compare("main").unwrap(), Compared::Changed);
        silent("a conversation");
        drop(changes);

        let mut apart = TaskGit::open(repo.path(), home.join("apart")).unwrap();
        let left_out = LeftOut::default();
        let objects = home.join("apart-objects");
        let files = apart.keep_files(objects, &left_out, Some(&Expected::default()));
        let diff = apart.diff(&base, &files.unwrap()).unwrap();
        assert_ne!(diff, b"");
        silent("the files that a commit would have");

        fixture.commit();
        silent("the commit");
        let commit = repo.head();
        assert_ne!(git.diff(&base, &commit).unwrap(), b"");
        silent("the diff for the checks");

        let error = git.ensure_matches(&commit, &left_out).unwrap_err();
        let error = describe(&error);
        assert!(error.ends_with(&format!("\n M {file}")), "{error}");
        silent("the checks");

        assert_eq!(commits::list(repo.path(), &base, &commit).unwrap().len(), 1);
        let mut patch = commits::commit_patch(repo.path(), &base, &commit).unwrap();
        assert_ne!(patch.read_to_end(&mut Vec::new()).unwrap(), 0);
        silent("the details");

        repo.git(&["status"]);
        assert!(fixture.has_run(), "git alone runs it");
    }
}

/// Git looks for the commits in the submodule if both sides of a merge moved it, as after a squash
/// of an earlier task.
#[test]
fn nothing_is_fetched_for_a_submodule_to_find_what_the_branch_has_merged() {
    let fixture = Fixture::new();
    let repo = &fixture.repo;
    let base = repo.head();
    let moved = |branch: &str, commit: &str| {
        repo.git(&["switch", "--quiet", "--create", branch, &base]);
        let entry = format!("160000,{},sub", commit.repeat(10));
        repo.git(&["update-index", "--cacheinfo", &entry]);
        repo.git(&["commit", "--quiet", "--message", branch]);
        repo.head()
    };
    let named = moved("base", "c0de");
    let start = moved("earlier", "beef");
    repo.git(&["merge", "--quiet", "--strategy=ours", "--no-edit", &named]);
    fixture.fetch_what_is_missing("sub");
    let mut bases = Bases::default();
    bases.add(Some(named.clone()));
    fixture.has_run();

    assert_eq!(bases.merged(&fixture.git(), &start).unwrap(), start);

    assert!(!fixture.has_run());
    let merge = ["merge-tree", "--write-tree", &named, &start];
    let merge = crate::repository::git::git(repo.path(), merge);
    assert!(!merge.succeeds().unwrap());
    assert!(fixture.has_run(), "git alone looks for them");
}

#[test]
fn no_program_of_a_submodule_runs_when_the_branch_moves_on() {
    for submodule in SUBMODULES {
        let fixture = Fixture::new();
        let repo = &fixture.repo;
        repo.git(&["config", "submodule.recurse", "true"]);
        let base = repo.head();
        let before = fixture.in_dir("sub", &["rev-parse", "HEAD"]);
        fixture.commit_in("sub");
        repo.write("code", "changed\n");
        fixture.commit();
        let newer = repo.head();
        let back = ["-c", "submodule.recurse=false", "reset", "--hard", &base];
        repo.git(&back);
        fixture.in_dir("sub", &["reset", "--soft", &before]);
        repo.write(format!("{submodule}/file"), "y\n");
        fixture.has_run();

        fixture.git().move_to(&newer).unwrap();

        assert!(!fixture.has_run(), "{submodule}");
        assert_eq!(repo.head(), newer);
        let code = fs::read_to_string(repo.path().join("code")).unwrap();
        assert_eq!(code, "changed\n");
        assert_eq!(fixture.in_dir("sub", &["rev-parse", "HEAD"]), before);
    }
}
