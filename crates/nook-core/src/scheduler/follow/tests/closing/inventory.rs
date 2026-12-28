//! Tests of what may go with the worktree in a drop by a rule, and what is left to a person.
//! They protect `docs/terminal-ui/closed-pull-requests.md#what-only-you-can-solve`.

use std::os::unix::fs::symlink;

use super::*;
use crate::error::describe;

/// Lets the setup clone the repository `library`, which has the submodule `inner`.
const CLONES: &str =
    "setup = \"git -c protocol.file.allow=always clone -q --recurse-submodules ~/library lib\"";

/// Lets Nook copy the file `.env`.
const COPIES: &str = "copy = [\".env\"]";

impl Fixture {
    /// Like [`Self::closed`], with `settings` for the worktree. Git ignores `out` and `.env`.
    async fn closed_with_worktree(settings: &'static str) -> Self {
        let begin = async move || Self::passed_with_worktree(settings).await;
        let mut fixture = Self::copied(&["passed_with_worktree", settings], begin).await;
        fixture.github.set_labeled_issues(&[LabeledIssue::new(7)]);
        fixture.close_on_github().await;
        fixture
    }

    /// The same, before the pull request is closed.
    async fn passed_with_worktree(settings: &str) -> Self {
        let fixture = Self::new();
        let before = fixture.repo.git(&["show", "main:nook.toml"]);
        let settings = format!("{before}\n[worktree]\n{settings}\n");
        fixture.repo.write_nook_toml(&settings);
        fixture.repo.write(".gitignore", "out/\n.env\n");
        fixture.repo.commit("ignore files");
        fixture.repo.write(".env", "TOKEN=1\n");

        let inner = TestRepo::init(fixture.home.path().join("inner"));
        inner.write("file", "x\n").commit("the inner one");
        let library = TestRepo::init(fixture.home.path().join("library"));
        library.write("file", "x\n").write(".gitignore", "out/\n");
        // The data of a test, which is no repository of anybody.
        for part in ["HEAD", "objects/x", "refs/x"] {
            library.write(format!("data.git/{part}"), "x\n");
        }
        let add = ["-c", "protocol.file.allow=always", "submodule", "-q", "add"];
        // A path of the test must not be in the commit, see `TempHome::copy_of`.
        library.git(&[&add[..], &["../inner", "inner"]].concat());
        library.commit("a library");

        fixture.passes_from(read(&LabeledIssue::new(7)), 1).await;
        fixture
    }

    fn path(&self, name: &str) -> PathBuf {
        self.task().worktree.join(name)
    }

    fn write(&self, name: &str, content: &str) {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    /// Git in the directory `dir` of the worktree.
    fn git_in(&self, dir: &str, args: &[&str]) -> String {
        git(&self.path(dir), args)
    }

    /// A commit in the repository `dir` that only the ref `name` there has.
    fn commit_in(&self, dir: &str, name: &str) -> String {
        let commit = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "mine"];
        let commit = self.git_in(dir, &commit);
        self.git_in(dir, &["update-ref", name, &commit]);
        commit
    }

    /// What the branch of the task has as the file `name`.
    fn on_the_branch(&self, name: &str) -> String {
        let file = format!("{}:{name}", self.task().branch);
        self.repo.git(&["show", &file])
    }

    async fn assert_goes(&mut self) {
        self.label();
        self.round().await;
        self.assert_dropped(1, BY_LABEL);
    }

    /// Checks that the task is left to a person because of `why`, that the reason names `path`
    /// at its end, and that nothing changes.
    async fn assert_stays(&mut self, why: &str, path: &str) {
        self.leave_something();
        self.assert_refused_and_untouched(why).await;
        let rules = self.rules().await;
        assert!(rules[0].ends_with(&format!(":\n{path}")), "{rules:?}");
    }

    /// Checks that the drop is put off because of `why` as long as `file` cannot be read, and
    /// that it works after that.
    async fn assert_waits_for(&mut self, file: &Path, why: &str) {
        self.label();
        let aside = self.home.path().join("aside");
        fs::rename(file, &aside).unwrap();
        // A link to itself cannot be followed, also by root.
        symlink(file.file_name().unwrap(), file).unwrap();
        let events = self.events();
        self.round().await;
        assert_eq!(self.events(), events, "{}", file.display());
        let put_off = self.put_off().await;
        assert!(put_off.contains("tries again"), "{put_off}");
        assert!(put_off.contains(why), "{put_off}");

        fs::remove_file(file).unwrap();
        fs::rename(&aside, file).unwrap();
        self.round().await;
        self.assert_dropped(1, BY_LABEL);
    }
}

const STAGED: &str = "what is only staged would be lost";
const REPOSITORIES: &str = "these are Git repositories of their own";

#[tokio::test]
async fn an_ignored_file_goes_unless_somebody_has_staged_it() {
    let mut fixture = Fixture::closed_with_worktree("").await;
    fixture.write("out/built", "x\n");
    fixture.assert_goes().await;

    for options in [&["-f"][..], &["-f", "-N"]] {
        let mut fixture = Fixture::closed_with_worktree("").await;
        fixture.write("out/report", "mine\n");
        let add = [&["add"], options, &["out/report"]].concat();
        fixture.git_in(".", &add);
        fixture.assert_stays(STAGED, "out/report").await;
        let content = fs::read_to_string(fixture.path("out/report")).unwrap();
        assert_eq!(content, "mine\n");
        // The person unstages it, and it is a file like the others.
        fixture.git_in(".", &["reset", "-q"]);
        let scheduler = &fixture.scheduler;
        scheduler.drop_task(project(), id(1), None).await.unwrap();
    }
}

/// `git status` says that the file is as it is staged.
#[tokio::test]
async fn what_is_staged_counts_also_if_git_must_not_look_at_the_file() {
    let mut fixture = Fixture::closed().await;
    fixture.write("code", "only staged\n");
    fixture.git_in(".", &["add", "code"]);
    fixture.git_in(".", &["update-index", "--assume-unchanged", "code"]);
    fixture.write("code", "mine\n");
    fixture.assert_stays(STAGED, "code").await;
}

/// It is in `HEAD`, or nobody has anything of it.
#[tokio::test]
async fn a_file_that_is_staged_as_deleted_keeps_nothing() {
    let mut fixture = Fixture::closed().await;
    fixture.git_in(".", &["rm", "-q", "code"]);
    fixture.assert_goes().await;
    let files = fixture
        .repo
        .git(&["ls-tree", "--name-only", "nook/1", "code"]);
    assert_eq!(files, "");
}

#[tokio::test]
async fn what_is_staged_in_a_worktree_whose_files_are_gone_is_left_to_a_person() {
    for is_staged in [true, false] {
        let mut fixture = Fixture::closed().await;
        fixture.git_in(".", &["rm", "-q", "--cached", "code"]);
        if is_staged {
            fixture.write("new", "mine\n");
            fixture.git_in(".", &["add", "new"]);
        }
        let place = fixture.git_dir();
        let git_dir = format!("--git-dir={}", place.display());
        fs::remove_dir_all(&fixture.task().worktree).unwrap();
        if !is_staged {
            // Until then, nobody knows what is staged.
            let pointer = place.join("gitdir");
            fixture.assert_waits_for(&pointer, "gitdir").await;
            continue;
        }
        fixture.assert_refused("its files are gone, but ").await;
        let rules = fixture.rules().await;
        assert!(rules[0].ends_with(":\nnew"), "{rules:?}");
        let staged = fixture.repo.git(&[&git_dir, "show", ":new"]);
        assert_eq!(staged, "mine");
    }
}

/// Git knows of the worktree, but nothing says that what it has is of the task.
#[tokio::test]
async fn a_worktree_that_is_gone_and_was_not_on_the_branch_is_left_to_a_person() {
    for command in ["checkout -q --detach", "checkout -qb other"] {
        let mut fixture = Fixture::closed().await;
        fixture.git_in(".", &command.split(' ').collect::<Vec<_>>());
        fixture.write("new", "mine\n");
        fixture.git_in(".", &["add", "new"]);
        let git_dir = format!("--git-dir={}", fixture.git_dir().display());
        fs::remove_dir_all(&fixture.task().worktree).unwrap();
        let why = "its files are gone, and it was not on the branch of the task";
        fixture.assert_refused(why).await;
        let staged = fixture.repo.git(&[&git_dir, "show", ":new"]);
        assert_eq!(staged, "mine");
        let scheduler = &fixture.scheduler;
        scheduler.drop_task(project(), id(1), None).await.unwrap();
    }

    // Git has nothing of it anymore.
    let mut fixture = Fixture::closed().await;
    fs::remove_dir_all(&fixture.task().worktree).unwrap();
    fixture.repo.git(&["worktree", "prune"]);
    fixture.assert_goes().await;
}

/// `git add -N` stages only the path.
#[tokio::test]
async fn a_new_file_of_which_only_the_path_is_staged_goes_with_the_commit() {
    let mut fixture = Fixture::closed().await;
    fixture.write("new", "mine\n");
    fixture.git_in(".", &["add", "-N", "new"]);
    fixture.assert_goes().await;
    assert_eq!(fixture.on_the_branch("new"), "mine");
}

/// Git says nothing about a file that it ignores.
#[tokio::test]
async fn a_copy_that_git_ignores_goes_only_as_nook_left_it() {
    let edited = "files that Nook copied into it were edited";
    let mut fixture = Fixture::closed_with_worktree(COPIES).await;
    fixture.assert_goes().await;

    let mut fixture = Fixture::closed_with_worktree(COPIES).await;
    fixture.write(".env", "TOKEN=2\n");
    fixture.assert_stays(edited, ".env").await;
    // A person who drops it hears the same, and can do what it says.
    let scheduler = fixture.scheduler.clone();
    let dropped = scheduler.drop_task(project(), id(1), None).await;
    let error = dropped.unwrap_err();
    assert!(describe(&error).contains(edited), "{error}");
    fs::remove_file(fixture.path(".env")).unwrap();
    scheduler.drop_task(project(), id(1), None).await.unwrap();

    // The branch has it.
    let mut fixture = Fixture::closed_with_worktree(COPIES).await;
    fixture.git_in(".", &["add", "-f", ".env"]);
    fixture.git_in(".", &["commit", "-qm", "with the copy"]);
    fixture.write(".env", "TOKEN=2\n");
    fixture.assert_goes().await;
    assert_eq!(fixture.on_the_branch(".env"), "TOKEN=2");
}

#[tokio::test]
async fn an_ignored_copy_that_cannot_be_read_only_puts_the_drop_off() {
    let mut fixture = Fixture::closed_with_worktree(COPIES).await;
    let copy = fixture.path(".env");
    let allow = |mode| fs::set_permissions(&copy, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o000);
    fixture.label();
    fixture.assert_put_off("cannot be read").await;
    allow(0o600);
    fixture.assert_goes().await;
}

/// A later try would only find out the same.
#[tokio::test]
async fn what_keeps_the_worktree_for_certain_counts_also_if_a_copy_cannot_be_read() {
    let mut fixture = Fixture::closed_with_worktree(COPIES).await;
    let copy = fixture.path(".env");
    let allow = |mode| fs::set_permissions(&copy, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o000);
    fixture.git_in(".", &["worktree", "lock", "."]);

    fixture.assert_refused("it is locked").await;

    allow(0o600);
}

/// Changes something in the worktree, and returns what the reason has to name.
type Changes = fn(&Fixture) -> String;

#[tokio::test]
async fn a_repository_that_the_setup_cloned_goes_only_if_nothing_in_it_would_be_lost() {
    let mut fixture = Fixture::closed_with_worktree(CLONES).await;
    assert!(fixture.path("lib/inner/file").exists());
    fixture.write("lib/out/built", "x\n");
    fixture.assert_goes().await;

    let cases: [(&str, Changes); 7] = [
        ("the repository lib has the commit ", |fixture| {
            fixture.commit_in("lib", "refs/heads/mine")
        }),
        ("the repository lib/inner has the commit ", |fixture| {
            fixture.commit_in("lib/inner", "refs/heads/mine")
        }),
        ("the repository lib, which the setup made, ", |fixture| {
            fixture.write("lib/file", "mine\n");
            " M lib/file".to_owned()
        }),
        ("the repository lib, which the setup made, ", |fixture| {
            fixture.write("lib/inner/new", "mine\n");
            "?? lib/inner/new".to_owned()
        }),
        (REPOSITORIES, |fixture| {
            git(
                &fixture.path("lib"),
                &["init", "-q", "--bare", "out/mine.git"],
            );
            "\nlib/out/mine.git".to_owned()
        }),
        // Git then takes its files for those of the worktree.
        ("too large for Nook to note", |fixture| {
            fs::remove_dir_all(fixture.path("lib/.git")).unwrap();
            "\nlib".to_owned()
        }),
        (REPOSITORIES, |fixture| {
            fs::create_dir(fixture.path("lib/more")).unwrap();
            fs::write(fixture.path("lib/more/.git"), "gitdir: nowhere\n").unwrap();
            "\nlib/more".to_owned()
        }),
    ];
    for (why, change) in cases {
        let mut fixture = Fixture::closed_with_worktree(CLONES).await;
        let names = change(&fixture);
        fixture.leave_something();
        fixture.assert_refused_and_untouched(why).await;
        let rules = fixture.rules().await;
        assert!(rules[0].contains(&names), "{names}: {rules:?}");
    }
}

/// Without a commit, there is nothing to compare its files with, and that does not change by itself.
#[tokio::test]
async fn a_repository_without_a_commit_that_the_setup_made_is_left_to_a_person() {
    let mut fixture = Fixture::closed_with_worktree("setup = \"git init -q data\"").await;
    let why = "the setup made this repository, and nothing is committed in it";
    fixture.assert_stays(why, "data").await;
}

/// Only the reflog of the worktree has it, which goes with the worktree.
#[tokio::test]
async fn a_commit_that_is_on_no_branch_is_left_to_a_person() {
    for is_gone in [false, true] {
        let mut fixture = Fixture::closed().await;
        fixture.git_in(".", &["checkout", "-q", "--detach"]);
        fixture.git_in(".", &["commit", "-q", "--allow-empty", "-m", "mine"]);
        let commit = fixture.git_in(".", &["rev-parse", "HEAD"]);
        fixture.git_in(".", &["checkout", "-q", "nook/1"]);
        let why = "only its Git directory names these commits, and they are on no branch";
        if is_gone {
            fs::remove_dir_all(&fixture.task().worktree).unwrap();
            fixture.assert_refused(why).await;
            let rules = fixture.rules().await;
            assert!(rules[0].ends_with(&format!(":\n{commit}")), "{rules:?}");
        } else {
            fixture.assert_stays(why, &commit).await;
        }
    }

    // One that a branch has is not lost, and the branch stays.
    let mut fixture = Fixture::closed().await;
    fixture.git_in(".", &["commit", "-q", "--allow-empty", "-m", "mine"]);
    let commit = fixture.git_in(".", &["rev-parse", "HEAD"]);
    fixture.git_in(".", &["reset", "-q", "--hard", "HEAD~"]);
    fixture.assert_goes().await;
    let once = fixture.repo.git(&["rev-list", "-g", "nook/1"]);
    assert!(once.contains(&commit), "{once}");
}

/// Only `MERGE_AUTOSTASH` names it, and neither `git status` nor the index shows it.
#[tokio::test]
async fn what_a_merge_put_aside_is_left_to_a_person_who_can_get_it_back() {
    let mut fixture = Fixture::closed().await;
    let theirs = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "theirs"];
    let theirs = fixture.git_in(".", &theirs);
    fixture.write("guarded", "only here\n");
    let merge = "merge -q --autostash --no-ff --no-commit";
    let merge: Vec<_> = { merge.split(' ') }.chain([&*theirs]).collect();
    fixture.git_in(".", &merge);
    let aside = fixture.git_dir().join("MERGE_AUTOSTASH");
    let commit = fs::read_to_string(aside).unwrap();
    let commit = commit.trim().to_owned();
    let content = fixture.git_in(".", &["show", &format!("{commit}:guarded")]);
    assert_eq!(content, "only here");
    assert!(
        !fixture
            .git_in(".", &["status", "--porcelain"])
            .contains("guarded")
    );

    let why = format!("only the commit {commit} has them");
    fixture
        .assert_refused_and_untouched("was not removed")
        .await;

    // A person who drops it does not lose it either, and can do what the refusal says.
    let scheduler = fixture.scheduler.clone();
    let dropped = scheduler.drop_task(project(), id(1), None).await;
    let error = describe(&dropped.unwrap_err());
    assert!(error.contains(&why), "{error}");
    fixture.git_in(".", &["merge", "--quit"]);
    assert_eq!(fixture.git_in(".", &["rev-parse", "stash"]), commit);
    scheduler.drop_task(project(), id(1), None).await.unwrap();
    assert_eq!(fixture.repo.git(&["rev-parse", "stash"]), commit);
}

/// Such as after a full disk. The next try would find the same.
#[tokio::test]
async fn a_damaged_note_of_what_git_put_aside_is_left_to_a_person_who_can_delete_it() {
    for name in ["MERGE_AUTOSTASH", "ORIG_HEAD"] {
        let mut fixture = Fixture::closed().await;
        let note = fixture.git_dir().join(name);
        let _ = fs::remove_file(&note);
        // What cannot be read now is tried again.
        symlink(name, &note).unwrap();
        fixture.label();
        fixture.assert_put_off("was not removed, because ").await;
        fs::remove_file(&note).unwrap();

        fs::write(&note, "").unwrap();
        fixture
            .assert_refused_and_untouched("was not removed")
            .await;
        let rules = fixture.rules().await;
        let damaged = format!("{name} is empty or damaged, so nobody can tell which commit");
        assert!(rules[0].contains(&damaged), "{rules:?}");
        assert!(rules[0].contains("and then delete the file"), "{rules:?}");

        let scheduler = fixture.scheduler.clone();
        if name == "MERGE_AUTOSTASH" {
            let dropped = scheduler.drop_task(project(), id(1), None).await;
            let error = describe(&dropped.unwrap_err());
            assert!(error.contains("was not removed"), "{error}");
            assert!(error.contains(&damaged), "{error}");
            fs::remove_file(&note).unwrap();
        }
        scheduler.drop_task(project(), id(1), None).await.unwrap();
        assert_eq!(fixture.task().state, TaskState::Dropped);
    }
}

/// The commit of the drop ends the merge, and with that Git brings back what it put aside.
#[tokio::test]
async fn a_person_who_drops_a_task_in_a_merge_with_changes_keeps_what_was_put_aside() {
    let fixture = Fixture::closed().await;
    let theirs = ["commit-tree", "main^{tree}", "-p", "HEAD", "-m", "theirs"];
    let theirs = fixture.git_in(".", &theirs);
    fixture.write("guarded", "only here\n");
    let merge = "merge -q --autostash --no-ff --no-commit";
    let merge: Vec<_> = { merge.split(' ') }.chain([&*theirs]).collect();
    fixture.git_in(".", &merge);

    let scheduler = &fixture.scheduler;
    let dropped = scheduler.drop_task(project(), id(1), None).await;
    let error = describe(&dropped.unwrap_err());
    assert!(error.contains(" M guarded"), "{error}");
    scheduler.drop_task(project(), id(1), None).await.unwrap();
    assert_eq!(fixture.on_the_branch("guarded"), "only here");
}

/// Only a person knows what is to become of it.
#[tokio::test]
async fn what_git_has_not_finished_in_the_worktree_is_left_to_a_person() {
    for (command, why) in [
        (
            "merge -q --no-ff --no-commit",
            "a merge is not finished in it",
        ),
        ("bisect start", "a bisect is not finished in it"),
    ] {
        let mut fixture = Fixture::closed().await;
        let theirs = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "theirs"];
        let theirs = fixture.git_in(".", &theirs);
        fixture.repo.git(&["branch", "theirs", &theirs]);
        let command: Vec<_> = { command.split(' ') }.chain(["theirs"]).collect();
        fixture.git_in(".", &command);
        fixture.leave_something();
        fixture.assert_refused_and_untouched(why).await;
        let scheduler = &fixture.scheduler;
        scheduler.drop_task(project(), id(1), None).await.unwrap();
    }
}

/// `git add` fails for it, whatever else there is.
#[tokio::test]
async fn a_repository_without_a_commit_is_left_to_a_person() {
    let mut fixture = Fixture::closed().await;
    fixture.git_in(".", &["init", "-q", "nested"]);
    fixture.write("nested/file", "mine\n");
    fixture.assert_stays(REPOSITORIES, "nested").await;
    assert!(fixture.path("nested/file").exists());
}

/// It is not certain that nothing was committed in it.
#[tokio::test]
async fn a_repository_whose_branch_cannot_be_read_only_puts_the_drop_off() {
    let mut fixture = Fixture::closed().await;
    fixture.git_in(".", &["init", "-q", "--initial-branch=main", "nested"]);
    let branch = fixture.path("nested/.git/refs/heads/main");
    symlink("main", &branch).unwrap();
    fixture.label();
    fixture.assert_put_off("nested").await;
    fs::remove_file(branch).unwrap();
    fixture.assert_refused(REPOSITORIES).await;
}

#[tokio::test]
async fn a_reflog_of_the_worktree_that_cannot_be_read_only_puts_the_drop_off() {
    let mut fixture = Fixture::closed().await;
    let file = fixture.git_dir().join("logs/HEAD");
    fixture.assert_waits_for(&file, "logs/HEAD").await;
}

#[tokio::test]
async fn what_is_in_the_place_of_a_clone_of_the_setup_goes_with_the_commit() {
    let mut fixture = Fixture::closed_with_worktree(CLONES).await;
    fs::remove_dir_all(fixture.path("lib")).unwrap();
    fixture.write("lib", "mine\n");
    fixture.assert_goes().await;
    assert_eq!(fixture.on_the_branch("lib"), "mine");
}

/// Git leaves out each of these without an error, and the commit would be lost.
#[tokio::test]
async fn a_name_in_a_clone_of_the_setup_that_cannot_be_read_only_puts_the_drop_off() {
    for (name, why) in [
        ("refs/tags/theirs", "refs/tags/theirs"),
        ("logs/refs/heads/main", "logs/refs/heads/main"),
        ("logs/HEAD", "logs/HEAD"),
        ("HEAD", "the repository lib cannot be read"),
    ] {
        let mut fixture = Fixture::closed_with_worktree(CLONES).await;
        fixture.git_in("lib", &["update-ref", "refs/tags/theirs", "HEAD"]);
        let file = fixture.path("lib/.git").join(name);
        fixture.assert_waits_for(&file, why).await;
    }
}

/// Git takes such a file for a changed one.
#[tokio::test]
async fn a_file_in_a_clone_of_the_setup_that_cannot_be_read_only_puts_the_drop_off() {
    let mut fixture = Fixture::closed_with_worktree(CLONES).await;
    let file = fixture.path("lib/file");
    let allow = |mode| fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o000);
    fixture.label();
    fixture.assert_put_off(" M lib/file").await;
    allow(0o644);
    fixture.assert_goes().await;
}

/// Nobody can tell whether it is still a repository.
#[tokio::test]
async fn a_clone_of_the_setup_that_cannot_be_entered_only_puts_the_drop_off() {
    let mut fixture = Fixture::closed_with_worktree(CLONES).await;
    let clone = fixture.path("lib");
    let allow = |mode| fs::set_permissions(&clone, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o000);
    fixture.label();
    fixture.assert_put_off("lib: Permission denied").await;
    allow(0o755);
    fixture.assert_goes().await;
}

#[tokio::test]
async fn a_repository_in_an_ignored_directory_is_left_to_a_person() {
    for (command, path) in [
        ("init -q out/deep/mine", "out/deep/mine"),
        ("init -q --bare out/mine.git", "out/mine.git"),
        ("worktree add -q --detach out/other", "out/other"),
    ] {
        let mut fixture = Fixture::closed_with_worktree("").await;
        fixture.git_in(".", &command.split(' ').collect::<Vec<_>>());
        fixture.assert_stays(REPOSITORIES, path).await;
        assert!(fixture.path(path).exists());
    }
}

/// Git commits each file of it, as of any other directory.
#[tokio::test]
async fn a_repository_that_is_data_of_the_project_goes_with_the_commit() {
    let mut fixture = Fixture::closed_with_worktree("").await;
    for part in ["HEAD", "objects/x", "refs/x"] {
        fixture.write(&format!("data.git/{part}"), "x\n");
    }
    // Neither has all that a repository has.
    fixture.write("out/one/HEAD", "x\n");
    fixture.write("out/two/objects/x", "x\n");
    fixture.write("out/two/refs/x", "x\n");
    fixture.assert_goes().await;
    assert_eq!(fixture.on_the_branch("data.git/HEAD"), "x");

    // Git ignores a part of it.
    let mut fixture = Fixture::closed_with_worktree("").await;
    for part in ["HEAD", "objects/x", "objects/out/x", "refs/x"] {
        fixture.write(&format!("data.git/{part}"), "x\n");
    }
    fixture.assert_stays(REPOSITORIES, "data.git").await;
}

/// Git only warns that it cannot look into a directory, so its commit would lack what is there.
#[tokio::test]
async fn a_directory_that_cannot_be_read_only_puts_the_drop_off() {
    for name in ["mine", "out"] {
        let mut fixture = Fixture::closed_with_worktree("").await;
        fixture.write(&format!("{name}/deep/file"), "x\n");
        let dir = fixture.path(name).join("deep");
        let allow = |mode| fs::set_permissions(&dir, fs::Permissions::from_mode(mode)).unwrap();
        allow(0o000);
        fixture.label();
        fixture.assert_put_off("deep").await;
        allow(0o700);
        fixture.assert_goes().await;
    }
}

/// Nobody can tell what was changed in there, and Git does not ignore it.
#[tokio::test]
async fn a_directory_of_the_setup_that_nook_did_not_note_is_left_to_a_person() {
    let setup = "setup = \"mkdir many few; touch few/1; cd many; touch $(seq 501)\"";
    let mut fixture = Fixture::closed_with_worktree(setup).await;
    fixture
        .assert_stays("too large for Nook to note", "many")
        .await;
}

#[tokio::test]
async fn a_branch_that_cannot_be_read_only_puts_the_drop_off() {
    let mut fixture = Fixture::closed().await;
    let file = fixture.repo.path().join(".git/refs/heads/nook/1");
    fixture.assert_waits_for(&file, "HEAD").await;
}

/// Git then leaves the worktree out of its list, as if it had forgotten it.
#[tokio::test]
async fn a_worktree_that_git_cannot_find_for_a_moment_only_puts_the_drop_off() {
    let mut fixture = Fixture::closed().await;
    let file = fixture.git_dir().join("gitdir");
    fixture.assert_waits_for(&file, "gitdir").await;
}
