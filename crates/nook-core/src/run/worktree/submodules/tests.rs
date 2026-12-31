//! What in a submodule keeps the worktree, see `docs/security-model.md#what-nook-protects`,
//! "A commit that is only in a submodule keeps the worktree, too."

use std::env;
use std::os::unix::fs::symlink;
use std::process::Command;

use nook_test_support::{TempHome, TestRepo, git, isolate_git, write_executable};
use tokio::task::spawn_blocking;

use super::*;
use crate::records::store::EventStore;
use crate::records::store::fixture::created;
use crate::records::task::TaskId;
use crate::repository::project::ProjectName;
use crate::repository::task_git::fixture::{ALLOW_FILES, SUBMODULES};
use crate::run::worktree::away;
use crate::system::paths::NookDir;
use crate::system::supervisor::Supervisor;
use crate::system::task_dir;

/// A worktree of a repository with the submodule `sub`, which has the submodule `inner`. Both are
/// filled in, and their remotes are the directories `outer` and `inner`.
struct Fixture {
    home: TempHome,
    nook: NookDir,
    project: ProjectName,
    supervisor: Supervisor,
    repo: TestRepo,
    worktree: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let (home, _) = TempHome::copy_of(&["worktree with submodules"], || Self::fill().home);
        Self::in_home(home)
    }

    /// With the files that are in `home` already.
    fn in_home(home: TempHome) -> Self {
        Self {
            nook: NookDir::new(home.nook_dir()),
            project: "app".parse().unwrap(),
            supervisor: Supervisor::new(),
            repo: TestRepo::at(home.path().join("repo")),
            worktree: home.path().join("worktree"),
            home,
        }
    }

    fn fill() -> Self {
        let home = TempHome::new();
        let library = |name: &str| {
            let library = TestRepo::init(home.path().join(name));
            library.write("file", "x\n");
            library
        };
        // The path of the home must not be in a commit, see `TempHome::copy_of`.
        let add = |repo: &TestRepo, library: &str, path: &str| {
            let add = ["submodule", "--quiet", "add", library, path];
            repo.git(&[&ALLOW_FILES[..], &add].concat());
        };
        let (inner, outer) = (library("inner"), library("outer"));
        inner.commit("a library");
        add(&outer, "../inner", "inner");
        outer.commit("a library with another one");
        let repo = TestRepo::init(home.path().join("repo"));
        add(&repo, "../outer", "sub");
        repo.commit("initial commit");
        let worktree = home.path().join("worktree");
        repo.git(&["worktree", "add", "--quiet", worktree.to_str().unwrap()]);
        let fixture = Self::in_home(home);
        fixture.fill_in(&fixture.worktree);
        fixture
    }

    /// One whose submodules are shallow and are filled in again, at commits that are not the tip
    /// of a branch of their remotes. The repository itself has none of them filled in.
    fn shallow() -> Self {
        let begins = ["worktree with shallow submodules"];
        let (home, _) = TempHome::copy_of(&begins, || Self::fill_shallow().home);
        Self::in_home(home)
    }

    fn fill_shallow() -> Self {
        let fixture = Self::new();
        let make_shallow = |repo: &TestRepo, name: &str| {
            let setting = format!("submodule.{name}.shallow");
            repo.git(&["config", "--file", ".gitmodules", &setting, "true"]);
            repo.commit("make it shallow")
        };
        let library = |name: &str| TestRepo::at(fixture.path(name));
        let outer = make_shallow(&library("outer"), "inner");
        fixture.repo.git(&["-C", "sub", "pull", "--quiet"]);
        assert_eq!(fixture.repo.git(&["-C", "sub", "rev-parse", "HEAD"]), outer);
        let base = make_shallow(&fixture.repo, "sub");
        for name in ["inner", "outer"] {
            library(name).write("later", "x\n").commit("a later one");
        }
        fs::remove_dir_all(fixture.repo.path().join(".git/modules")).unwrap();

        fixture.git(".", &["submodule", "--quiet", "deinit", "--force", "--all"]);
        fs::remove_dir_all(fixture.git_dir_of(".").join(MODULES)).unwrap();
        fixture.git(".", &["reset", "--quiet", "--hard", &base]);
        // Git makes no shallow clone of a path, and the submodules are relative to this.
        let origin = format!("file://{}", fixture.repo.path().display());
        fixture.repo.git(&["remote", "add", "origin", &origin]);
        fixture.fill_in(&fixture.worktree);
        fixture.repo.git(&["remote", "remove", "origin"]);
        for sub in SUBMODULES {
            let is_shallow = fixture.git(sub, &["rev-parse", "--is-shallow-repository"]);
            assert_eq!(is_shallow, "true");
            let unknown = fixture.git(sub, &["rev-list", "HEAD", "--not", "--remotes"]);
            let commit = fixture.git(sub, &["rev-parse", "HEAD"]);
            assert!(unknown.starts_with(&commit), "{unknown}");
        }
        fixture
    }

    /// What the submodules have checked out, as after a setup that has just filled them in.
    fn checked_out(&self) -> Vec<String> {
        let commits = SUBMODULES.map(|sub| self.git(sub, &["rev-parse", "HEAD"]));
        commits.into()
    }

    fn seen(&self) -> Seen {
        Seen::now(&self.nook, &self.worktree, self.path("index")).unwrap()
    }

    /// What a setup brought in if there was no repository before it.
    fn named(&self) -> BTreeSet<String> {
        let nothing = Seen {
            modules: PathBuf::new(),
            repositories: BTreeMap::new(),
        };
        self.seen().brought_since(&nothing)
    }

    /// Clones `from` as a setup does for a submodule, and makes a commit in there that only a
    /// branch has.
    fn clone_to_modules(&self, from: &Path, name: &str) -> String {
        let place = self.git_dir_of(".").join(MODULES).join(name);
        let files = self.path(&format!("files of {name}"));
        let into = ["--separate-git-dir", place.to_str().unwrap()];
        let paths = [from.to_str().unwrap(), files.to_str().unwrap()];
        let clone = [&["clone", "--quiet"][..], &into, &paths].concat();
        git(self.home.path(), &clone);
        let tree = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", name];
        let commit = git(&files, &tree);
        git(&files, &["branch", "brought", &commit]);
        commit
    }

    /// Empties the submodule in `sub`, so that the repository of that can be moved. Returns it.
    fn without_inner(&self) -> PathBuf {
        let repository = self.git_dir_of("sub");
        self.git("sub", &["submodule", "--quiet", "deinit", "--all"]);
        fs::remove_dir_all(repository.join(MODULES)).unwrap();
        // It is relative to the place of the repository.
        self.git("sub", &["config", "--unset", "core.worktree"]);
        repository
    }

    /// Lets the repository `git_dir` take objects from the directories `lines` too.
    fn borrow(&self, git_dir: &Path, lines: &str) -> PathBuf {
        assert!(git_dir.starts_with(self.home.path().canonicalize().unwrap()));
        let file = git_dir.join("objects").join(ALTERNATES);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, lines).unwrap();
        file
    }

    fn fill_in(&self, worktree: &Path) {
        assert!(worktree.starts_with(self.home.path()));
        let fill_in = ["submodule", "--quiet", "update", "--init", "--recursive"];
        git(worktree, &[&ALLOW_FILES[..], &fill_in].concat());
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    /// Git in the directory `dir` of the worktree.
    fn git(&self, dir: &str, args: &[&str]) -> String {
        git(&self.worktree.join(dir), args)
    }

    fn git_dir_of(&self, dir: &str) -> PathBuf {
        self.git(dir, &["rev-parse", "--absolute-git-dir"]).into()
    }

    /// What a refusal ends with that names the last way out.
    fn give_up(&self) -> String {
        let git = TaskGit::open(&self.worktree, self.path("index")).unwrap();
        give_up(git.common_dir(), &self.worktree)
    }

    /// A commit in the submodule `sub` that has no name there.
    fn commit(&self, sub: &str, message: &str) -> String {
        self.git(
            sub,
            &["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", message],
        )
    }

    /// A commit in the submodule `sub` that only a branch there has.
    fn on_a_branch(&self, sub: &str) -> String {
        let commit = self.commit(sub, "on a branch");
        self.git(sub, &["update-ref", "refs/heads/mine", &commit]);
        commit
    }

    fn keeper(&self) -> Keeper<'_> {
        Keeper {
            nook: &self.nook,
            project: &self.project,
            id: TaskId::new(1).unwrap(),
            runs: 1,
            supervisor: &self.supervisor,
        }
    }

    fn check(&self) -> Result<(), String> {
        self.check_after(&[])
    }

    /// As if the setup had brought in the commits `before`.
    fn check_after(&self, before: &[String]) -> Result<(), String> {
        let git = TaskGit::open(&self.worktree, self.path("index")).unwrap();
        let submodules = git.submodules().unwrap();
        let checked = check(&git, &submodules, before, Some(self.keeper()));
        checked.map_err(|error| describe(&error))
    }

    fn refused(&self) -> String {
        self.check().unwrap_err()
    }

    /// Asserts that the worktree stays because `whose` has the `commit`.
    fn keeps(&self, whose: &str, commit: &str) {
        let error = self.refused();
        let worktree = self.worktree.display();
        let says = format!(
            "the worktree {worktree} was not removed, because {whose} has the commit {commit}"
        );
        assert!(error.starts_with(&says), "{error}\n{says}");
    }

    fn remove_gone(&self) -> Result<Option<String>, Error> {
        fs::remove_dir_all(&self.worktree).unwrap();
        remove_gone(self.repo.path(), &self.worktree, &[], None)
    }

    fn is_listed(&self) -> bool {
        let list = self.repo.git(&["worktree", "list", "--porcelain"]);
        list.contains("refs/heads/worktree")
    }

    /// Runs `command`, which a message names, somewhere else than in the worktree. Returns what it
    /// prints.
    fn follow(&self, command: &str, branch: &str) -> String {
        let command = command.replace("<remote>", "origin");
        let command = command.replace("<branch>", branch);
        let output = self.run(&command);
        assert!(output.status.success(), "{command}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn run(&self, command: &str) -> std::process::Output {
        let mut shell = Command::new("/bin/sh");
        shell.args(["-c", command]).current_dir(self.home.path());
        crate::system::spawn::output(isolate_git(&mut shell)).unwrap()
    }
}

#[test]
fn each_name_of_a_commit_that_is_only_in_a_submodule_keeps_the_worktree() {
    let fixture = Fixture::new();
    fixture.check().unwrap();
    for sub in SUBMODULES {
        let git = |args: &[&str]| fixture.git(sub, args);
        let whose = format!("the submodule {sub}");
        let commit = fixture.commit(sub, "mine");
        fixture.check().expect("nothing names it");

        for name in ["refs/heads/mine", "refs/tags/mine", "refs/other/mine"] {
            git(&["update-ref", name, &commit]);
            fixture.keeps(&whose, &commit);
            git(&["update-ref", "-d", name]);
            fixture.check().unwrap();
        }

        git(&["tag", "--annotate", "--message", "x", "mine", &commit]);
        fixture.keeps(&whose, &commit);
        git(&["tag", "--delete", "mine"]);

        let before = git(&["rev-parse", "HEAD"]);
        git(&["checkout", "--quiet", "--detach", &commit]);
        fixture.keeps(&whose, &commit);
        // Only the reflog names it now.
        git(&["checkout", "--quiet", "--detach", &before]);
        fixture.keeps(&whose, &commit);
        git(&["reflog", "expire", "--expire=now", "--all"]);
        fixture.check().unwrap();

        fs::write(fixture.worktree.join(sub).join("file"), "mine\n").unwrap();
        git(&["stash", "--quiet"]);
        fixture.keeps(&whose, &git(&["rev-parse", "stash"]));
        git(&["stash", "clear"]);
        fixture.check().unwrap();
    }
}

impl Fixture {
    /// Leaves the directory `dir` of the worktree as `git merge --autostash` does until the merge
    /// is committed. Returns the commit with the changes.
    fn put_aside(&self, dir: &str) -> String {
        let new = self.worktree.join(dir).join("new");
        fs::write(&new, "mine\n").unwrap();
        self.git(dir, &["add", "new"]);
        let commit = self.git(dir, &["stash", "create"]);
        self.git(dir, &["rm", "--quiet", "--force", "new"]);
        let note = self.git_dir_of(dir).join("MERGE_AUTOSTASH");
        fs::write(note, format!("{commit}\n")).unwrap();
        commit
    }
}

#[test]
fn what_git_put_aside_keeps_the_worktree_until_the_stash_has_it() {
    let fixture = Fixture::new();
    for sub in SUBMODULES {
        let commit = fixture.put_aside(sub);
        fixture.keeps(&format!("the submodule {sub}"), &commit);
        fs::remove_file(fixture.git_dir_of(sub).join("MERGE_AUTOSTASH")).unwrap();
        fixture.check().unwrap();
    }

    let commit = fixture.put_aside(".");
    let only = format!("only the commit {commit} has them");
    let error = fixture.refused();
    assert!(error.contains(&only), "{error}");
    // What it says helps, and the stash stays with the repository.
    fixture.git(".", &["merge", "--quit"]);
    assert_eq!(fixture.repo.git(&["rev-parse", "stash"]), commit);
    fixture.check().unwrap();
}

/// Whoever cleans, drops, or merges hears what is wrong and what to do.
#[test]
fn a_damaged_note_of_what_git_put_aside_keeps_the_worktree_until_a_person_deletes_it() {
    let fixture = Fixture::new();
    let begin = format!(
        "the worktree {} was not removed, because ",
        fixture.worktree.display()
    );
    let refused = || {
        let git = TaskGit::open(&fixture.worktree, fixture.path("index")).unwrap();
        let submodules = git.submodules().unwrap();
        let checked = check(&git, &submodules, &[], Some(fixture.keeper()));
        let error = checked.unwrap_err();
        let says = describe(&error);
        assert!(says.starts_with(&begin), "{says}");
        let give_up = fixture.give_up();
        assert!(says.ends_with(&format!("; {give_up}")), "{says}");
        (matches!(error, Error::Refused { .. }), says)
    };
    for sub in [".", "sub"] {
        let commit = fixture.put_aside(sub);
        let note = fixture.git_dir_of(sub).join("MERGE_AUTOSTASH");
        fs::write(&note, "").unwrap();
        let (is_for_a_person, says) = refused();
        assert!(is_for_a_person, "{says}");
        let file = canonical(&note);
        let damaged = format!("the file {} is empty or damaged", file.display());
        assert!(says.contains(&damaged), "{says}");

        // What it says helps, wherever the person is.
        let between = |from: &str, to: &str| {
            let (_, rest) = says.split_once(from).unwrap();
            rest.split_once(to).unwrap().0.to_owned()
        };
        // A newer Git finds the damaged file too, and so ends with an error.
        let found = fixture.run(&between("each dangling commit that ", " lists"));
        let listed = String::from_utf8_lossy(&found.stdout);
        let dangling = format!("dangling commit {commit}");
        assert!(listed.contains(&dangling), "{found:?}");
        let show = between("lists, with ", ", keep").replace("<commit>", &commit);
        assert!(fixture.follow(&show, "").contains(&commit), "{show}");
        let keep = between("what you need with ", ", and then delete the file");
        let keep = keep.replace("<name>", "kept").replace("<commit>", &commit);
        fixture.follow(&keep, "");
        assert_eq!(fixture.git(sub, &["rev-parse", "kept"]), commit);
        fs::remove_file(&note).unwrap();
        if sub != "." {
            fixture.keeps("the submodule sub", &commit);
            fixture.git(sub, &["branch", "--quiet", "-D", "kept"]);
        }

        // A link to itself cannot be read, and that can be over in a moment.
        symlink("MERGE_AUTOSTASH", &note).unwrap();
        let (is_for_a_person, says) = refused();
        assert!(!is_for_a_person, "{says}");
        assert!(says.contains("MERGE_AUTOSTASH"), "{says}");
        if sub == "sub" {
            let (_, remove) = says.split_once("remove it with ").unwrap();
            let (remove, _) = remove.split_once(", without the teardown").unwrap();
            fixture.follow(remove, "");
            assert!(!fixture.worktree.exists());
            assert!(!fixture.is_listed());
            return;
        }
        fs::remove_file(&note).unwrap();
        fixture.check().unwrap();
    }
}

#[test]
fn what_git_put_aside_is_not_lost_with_a_worktree_whose_directory_is_gone() {
    let fixture = Fixture::new();
    let commit = fixture.put_aside(".");
    let error = describe(&fixture.remove_gone().unwrap_err());
    let only = format!("only the commit {commit} has them");
    assert!(error.contains(&only), "{error}");
    assert!(fixture.is_listed());
}

#[test]
fn the_refusal_names_the_newest_commit_says_how_many_there_are_and_what_to_do() {
    let fixture = Fixture::new();
    fixture.on_a_branch("sub");
    let error = fixture.refused();
    assert!(!error.contains(" more, "), "{error}");
    let newest = {
        let identity = ["-c", "user.name=a", "-c", "user.email=a@example.com"];
        let commit = ["commit", "--quiet", "--allow-empty", "-m"];
        for message in ["one", "two"] {
            fixture.git("sub", &[&identity[..], &commit, &[message]].concat());
        }
        fixture.git("sub", &["update-ref", "-d", "refs/heads/mine"]);
        fixture.git("sub", &["rev-parse", "HEAD"])
    };

    let error = fixture.refused();

    let worktree = fixture.worktree.display();
    let repository = fixture.git_dir_of("sub").canonicalize().unwrap();
    let git = format!("git --git-dir='{}' --work-tree=.", repository.display());
    assert_eq!(
        error,
        format!(
            "the worktree {worktree} was not removed, because the submodule sub has the commit \
             {newest} and 1 more, and nook knows of no remote and no submodule of the repository \
             that has it too; if no branch of a remote has it, push it to one with {git} push \
             <remote> {newest}:refs/heads/<branch>, and in a shallow clone, which does not note \
             that, run {git} fetch --unshallow <remote> <branch>:refs/remotes/<remote>/<branch> \
             after it; or {}",
            fixture.give_up()
        )
    );
}

#[test]
fn a_path_is_one_word_of_the_shell_whatever_it_has() {
    for path in [
        &b"/a b/$HOME"[..],
        b"/it's/`x`/\"y\"/\\",
        b"/it's/`x`/\"y\"/\\/100%/a-b_c.1/\xff7\n/z",
    ] {
        let word = quoted(Path::new(OsStr::from_bytes(path)));
        let command = format!("printf %s {word}");
        let output = crate::system::spawn::output(Command::new("/bin/sh").args(["-c", &command]));
        assert_eq!(output.unwrap().stdout, path, "{word}");
    }
    let readable = quoted(Path::new(OsStr::from_bytes(b"/a-b_c.1/\xff")));
    assert_eq!(readable, r#""$(printf '/a-b_c.1/\377')""#);
}

/// Not every file system takes such a name. Those of Linux do, and that of macOS does not.
#[test]
fn a_submodule_whose_name_is_not_utf8_is_looked_at_and_the_refusal_helps() {
    let fixture = Fixture::new();
    let repository = fixture.without_inner();
    let place = repository.with_file_name(OsStr::from_bytes(b"it's \xff"));
    if fs::rename(&repository, &place).is_err() {
        return;
    }
    let pointer = [b"gitdir: ", place.as_os_str().as_bytes(), b"\n"].concat();
    fs::write(fixture.worktree.join("sub/.git"), pointer).unwrap();
    fixture.check().unwrap();
    let commit = fixture.on_a_branch("sub");

    let error = fixture.refused();

    let says = format!("because the submodule sub has the commit {commit}, ");
    assert!(error.contains(&says), "{error}");
    let (_, push) = error.split_once("push it to one with ").unwrap();
    let (push, _) = push.split_once(", and in a shallow clone").unwrap();
    fixture.follow(push, "theirs");
    fixture.check().unwrap();
}

#[test]
fn a_shallow_submodule_that_the_setup_filled_in_does_not_keep_the_worktree() {
    let fixture = Fixture::shallow();
    fixture.refused();
    let before = fixture.checked_out();
    fixture.check_after(&before).unwrap();
    for one in &before {
        let error = fixture.check_after(std::slice::from_ref(one)).unwrap_err();
        assert!(!error.contains(one), "{error}");
    }

    fs::remove_dir_all(&fixture.worktree).unwrap();
    let remove = |before| remove_gone(fixture.repo.path(), &fixture.worktree, before, None);
    remove(&[]).unwrap_err();
    assert_eq!(remove(&before).unwrap(), None);
    assert!(!fixture.is_listed());
}

/// The start of a task can have the work of another agent. A pull request can also be merged
/// although nobody has pushed the commit in the submodule.
#[test]
fn a_commit_that_only_the_repository_names_for_a_submodule_proves_nothing() {
    let fixture = Fixture::shallow();
    let before = fixture.checked_out();
    let identity = ["-c", "user.name=a", "-c", "user.email=a@example.com"];
    let commit_all = |dir: &str| {
        let commit = ["commit", "--quiet", "--allow-empty", "--all", "-m", "mine"];
        fixture.git(dir, &[&identity[..], &commit].concat());
        fixture.git(dir, &["rev-parse", "HEAD"])
    };
    let refused = |sub: &str, commit: &str| {
        let error = fixture.check_after(&before).unwrap_err();
        let says = format!("the submodule {sub} has the commit {commit}, ");
        assert!(error.contains(&says), "{error}\n{says}");
    };
    let inner = commit_all("sub/inner");
    let outer = commit_all("sub");
    let task = commit_all(".");
    assert!(
        fixture
            .git(".", &["ls-tree", &task, "sub"])
            .contains(&outer)
    );
    assert!(
        fixture
            .git("sub", &["ls-tree", &outer, "inner"])
            .contains(&inner)
    );
    for name in ["refs/heads/start", "refs/remotes/origin/main"] {
        fixture.repo.git(&["update-ref", name, &task]);
    }
    refused("sub", &outer);

    // The outer one is somewhere else, but not the one that it names.
    fixture.git("sub", &["update-ref", "refs/remotes/origin/mine", &outer]);
    refused("sub/inner", &inner);
    fixture.git(
        "sub/inner",
        &["update-ref", "refs/remotes/origin/mine", &inner],
    );
    fixture.check_after(&before).unwrap();
}

#[test]
fn what_the_setup_brought_in_proves_all_that_it_leads_to_and_nothing_else() {
    let fixture = Fixture::new();
    let git = |args: &[&str]| fixture.git("sub", args);
    let old = fixture.commit("sub", "old");
    let new = git(&["commit-tree", "HEAD^{tree}", "-p", &old, "-m", "new"]);
    git(&["update-ref", "refs/heads/mine", &new]);
    // The other one can be the whole history.
    assert_eq!(fixture.named(), BTreeSet::from([new.clone()]));
    fixture.check_after(std::slice::from_ref(&new)).unwrap();
    fixture.check_after(&[old]).unwrap_err();

    let other = fixture.commit("sub", "of the agent");
    git(&["update-ref", "refs/heads/other", &other]);
    let error = fixture.check_after(&[new]).unwrap_err();
    assert!(error.contains(&format!("the commit {other}, ")), "{error}");
}

#[test]
fn only_what_has_a_name_and_no_remote_is_named() {
    let fixture = Fixture::new();
    assert_eq!(fixture.named(), BTreeSet::new());
    let mut expected = BTreeSet::new();
    for sub in SUBMODULES {
        expected.insert(fixture.on_a_branch(sub));
        assert_eq!(fixture.named(), expected);
        let left = fixture.commit(sub, "only in the reflog");
        let before = fixture.git(sub, &["rev-parse", "HEAD"]);
        for commit in [&left, &before] {
            fixture.git(sub, &["checkout", "--quiet", "--detach", commit]);
        }
        expected.insert(left);
        assert_eq!(fixture.named(), expected);
    }

    // Nobody can tell what is in this one.
    fs::remove_file(fixture.git_dir_of("sub").join("logs/HEAD")).unwrap();
    let named = fixture.named();
    assert_eq!(named.len(), 2);
    assert!(named.is_subset(&expected));
}

/// A person can work in it after a setup that failed, and also while the next one runs.
#[test]
fn a_repository_that_was_there_before_the_setup_has_nothing_from_it() {
    let fixture = Fixture::new();
    let before = fixture.seen();
    let commit = fixture.on_a_branch("sub");
    assert_eq!(fixture.seen().brought_since(&before), BTreeSet::new());
    // Another one that is new counts all the same.
    let brought = fixture.clone_to_modules(&fixture.path("inner"), "new");
    let expected = BTreeSet::from([brought.clone()]);
    assert_eq!(fixture.seen().brought_since(&before), expected);

    // The setup merges what it brings with what was there.
    let before = fixture.seen();
    let merge = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-p", "mine"];
    let merge = fixture.git("sub", &[&merge[..], &["-m", "merge"]].concat());
    fixture.git("sub", &["update-ref", "refs/heads/mine", &merge]);
    assert_eq!(fixture.seen().brought_since(&before), BTreeSet::new());
    let error = fixture.check_after(&[brought]).unwrap_err();
    assert!(error.contains(&merge), "{error}");
    assert!(!error.contains(&commit), "{error}");
}

/// Such as something staged, which a setup can take away again.
#[test]
fn nothing_is_from_a_setup_if_nobody_can_tell_what_was_there_before_it() {
    let fixture = Fixture::new();
    fixture.on_a_branch("sub");
    fs::write(fixture.worktree.join("sub/file"), "mine\n").unwrap();
    fixture.git("sub", &["add", "file"]);
    let before = fixture.seen();
    fixture.git("sub", &["reset", "--quiet", "--hard"]);
    fixture.clone_to_modules(&fixture.path("inner"), "new");
    assert_eq!(fixture.seen().brought_since(&before), BTreeSet::new());

    // Nobody can tell after it what is in the old one, which the new one can have, too.
    let before = fixture.seen();
    fixture.clone_to_modules(&fixture.path("inner"), "newer");
    fs::remove_file(fixture.git_dir_of("sub").join("logs/HEAD")).unwrap();
    assert_eq!(fixture.seen().brought_since(&before), BTreeSet::new());

    // Not even the list can be read.
    let pointer = fixture.worktree.join("sub/.git");
    fs::write(pointer, "gitdir: nowhere\n").unwrap();
    Seen::now(&fixture.nook, &fixture.worktree, fixture.path("index")).unwrap_err();
}

/// The temporary files of the task go, so a commit that is only there and in a submodule is still
/// theirs once the setup has copied the submodule, and still of the setup if that brought it.
#[test]
fn a_remote_in_the_directory_of_nook_says_nothing_about_what_the_setup_brought() {
    let fixture = Fixture::new();
    let keeper = fixture.keeper();
    let temporary = task_dir::create(keeper.nook, keeper.project, keeper.id).unwrap();
    let cache = temporary.join("cache");
    let cache = cache.to_str().unwrap();
    fixture.git("sub", &["init", "--quiet", "--bare", cache]);
    let commit = fixture.on_a_branch("sub");
    fixture.git("sub", &["remote", "add", "cache", cache]);
    fixture.git("sub", &["push", "--quiet", "cache", "mine"]);
    assert_eq!(fixture.named(), BTreeSet::from([commit]));

    let before = fixture.seen();
    let modules = fixture.git_dir_of(".").join(MODULES);
    fixture.clone_to_modules(&modules.join("sub"), "copy");
    assert_eq!(fixture.seen().brought_since(&before), BTreeSet::new());
}

/// As `git submodule absorbgitdirs` does, or a setup that has a cache.
#[test]
fn a_repository_that_the_setup_moves_or_copies_is_not_from_it() {
    let fixture = Fixture::new();
    let modules = fixture.git_dir_of(".").join(MODULES);
    let before = fixture.seen();
    // A person makes it while the setup runs.
    fixture.on_a_branch("sub");
    fixture.clone_to_modules(&modules.join("sub"), "copy");
    let new = fixture.clone_to_modules(&fixture.path("inner"), "new");
    let brought = fixture.seen().brought_since(&before);
    assert_eq!(brought, BTreeSet::from([new]), "the copy has theirs, too");

    // It had the commit already, and forgets it.
    let fixture = Fixture::new();
    let modules = fixture.git_dir_of(".").join(MODULES);
    fixture.on_a_branch("sub");
    let before = fixture.seen();
    fixture.clone_to_modules(&modules.join("sub"), "copy");
    fixture.git("sub", &["update-ref", "-d", "refs/heads/mine"]);
    assert_eq!(fixture.seen().brought_since(&before), BTreeSet::new());

    let fixture = Fixture::new();
    let modules = fixture.git_dir_of(".").join(MODULES);
    let before = fixture.seen();
    fixture.on_a_branch("sub");
    fixture.git(".", &["submodule", "--quiet", "deinit", "--force", "sub"]);
    fs::rename(modules.join("sub"), modules.join("moved")).unwrap();
    assert_eq!(fixture.seen().brought_since(&before), BTreeSet::new());
}

/// Nook lists one in a submodule only if a commit names that, so it can have been there before.
#[test]
fn only_a_repository_where_git_puts_those_of_submodules_is_from_the_setup() {
    let fixture = Fixture::new();
    let repository = fixture.without_inner();
    let pointer = fixture.worktree.join("sub/.git");
    let commit = fixture.on_a_branch("sub");
    assert_eq!(fixture.named(), BTreeSet::from([commit]));
    fs::remove_file(&pointer).unwrap();
    fs::rename(repository, &pointer).unwrap();
    assert_eq!(fixture.named(), BTreeSet::new());
}

/// The teardown can delete those, and then nobody can push a commit that somebody makes meanwhile.
#[test]
fn a_submodule_that_borrows_its_objects_from_what_goes_is_refused_with_what_helps() {
    for from in ["temporary", "submodule", "outside"] {
        let fixture = Fixture::new();
        let (sub, repository) = ("sub", fixture.git_dir_of("sub").canonicalize().unwrap());
        let lender = match from {
            "temporary" => {
                let keeper = fixture.keeper();
                let dir = task_dir::create(keeper.nook, keeper.project, keeper.id).unwrap();
                dir.join("lender")
            }
            "submodule" => fixture.git_dir_of(".").join("modules/lender"),
            _ => fixture.path("lender"),
        };
        git(
            fixture.home.path(),
            &["clone", "--quiet", "--mirror", repository.to_str().unwrap()]
                .into_iter()
                .chain([lender.to_str().unwrap()])
                .collect::<Vec<_>>(),
        );
        if from == "submodule" {
            // It has a reflog, and a remote that has everything.
            fs::create_dir_all(lender.join("logs")).unwrap();
            fs::write(lender.join("logs/HEAD"), "").unwrap();
            let outer = fixture.path("outer");
            let set = ["config", "remote.origin.url", outer.to_str().unwrap()];
            git(&lender, &set);
            git(&lender, &["config", "remote.origin.mirror", "false"]);
            git(&lender, &["config", "core.bare", "true"]);
        }
        let objects = lender.join("objects").canonicalize().unwrap();
        let commit = {
            let tree = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "lent"];
            git(&lender, &tree)
        };
        let file = fixture.borrow(&repository, &format!("{}\n", objects.display()));
        fixture.git(sub, &["update-ref", "refs/remotes/origin/mine", &commit]);
        if from == "outside" {
            fixture.check().unwrap();
            continue;
        }

        let error = fixture.refused();

        let command = format!(
            "git --git-dir='{}' --work-tree=. repack -a -d && rm '{}'",
            repository.display(),
            file.canonicalize().unwrap().display()
        );
        let says = format!(
            "because the submodule sub needs the objects in {}, which goes with the worktree or \
             with the temporary files of the task; to give it all that it needs, run {command}",
            objects.display()
        );
        assert!(error.ends_with(&says), "{error}\n{says}");
        fixture.follow(&command, "");
        fs::remove_dir_all(&lender).unwrap();
        fixture.git(sub, &["rev-list", "--objects", &commit]);
        fixture.check().unwrap();

        // What is gone already cannot go. Git says itself if something is missing.
        fixture.borrow(&repository, &format!("{}\n", objects.display()));
        fixture.check().unwrap();
    }
}

/// The teardown can delete those, and with them a commit that somebody makes meanwhile.
#[test]
fn a_repository_that_is_with_the_temporary_files_is_refused() {
    for part in ["", "objects"] {
        let fixture = Fixture::new();
        let keeper = fixture.keeper();
        let temporary = task_dir::create(keeper.nook, keeper.project, keeper.id).unwrap();
        let repository = fixture.without_inner();
        let pointer = fixture.worktree.join("sub/.git");
        let place = temporary.canonicalize().unwrap().join("mine");
        fs::rename(repository.join(part), &place).unwrap();
        if part.is_empty() {
            fs::write(&pointer, format!("gitdir: {}\n", place.display())).unwrap();
        } else {
            symlink(&place, repository.join(part)).unwrap();
        }

        let error = fixture.refused();

        let missing = if part.is_empty() {
            place.join("objects")
        } else {
            place.clone()
        };
        let says = format!(
            "it needs {}, which goes with the temporary files of the task; move its repository \
             to the submodule, in place of the file .git; {}",
            missing.display(),
            fixture.give_up()
        );
        assert!(error.ends_with(&says), "{error}\n{says}");
        if part.is_empty() {
            fs::remove_file(&pointer).unwrap();
            fs::rename(&place, &pointer).unwrap();
            fixture.check().unwrap();
        }
    }
}

/// Its refs are gone with the repository, wherever its objects are.
#[test]
fn a_repository_that_goes_without_its_objects_does_not_stay() {
    let home = TempHome::new();
    let home = home.path().canonicalize().unwrap();
    git(&home, &["init", "--quiet", "--bare", "going"]);
    fs::rename(home.join("going/objects"), home.join("objects")).unwrap();
    symlink(home.join("objects"), home.join("going/objects")).unwrap();
    assert!(is_whole_without(&home.join("going"), &[home.join("other")]));
    assert!(!is_whole_without(
        &home.join("going"),
        &[home.join("going")]
    ));
}

/// Git itself says nothing about one that is missing.
#[test]
fn every_directory_with_objects_is_found_as_git_does() {
    let home = TempHome::new();
    let home = home.path().canonicalize().unwrap();
    for name in ["one", "two", "three"] {
        git(&home, &["init", "--quiet", "--bare", name]);
    }
    let [one, two, three] = ["one", "two", "three"].map(|name| home.join(name).join("objects"));
    let names = |objects: &Path, lines: &str| {
        fs::write(objects.join(ALTERNATES), lines).unwrap();
    };
    let whole = || is_whole_without(&home.join("one"), &[home.join("three")]);
    let alone = std::slice::from_ref(&one);
    assert_eq!(objects_of(&home.join("one")).unwrap(), alone);
    names(&one, "# a comment\n\n../../two/objects\n");
    let both = [one.clone(), two.clone()];
    assert_eq!(objects_of(&home.join("one")).unwrap(), both);
    assert!(whole());
    // Through the second one, and that names the first one again.
    names(&two, &format!("{}\n{}\n", one.display(), three.display()));
    let all = [one.clone(), two.clone(), three.clone()];
    assert_eq!(objects_of(&home.join("one")).unwrap(), all);
    assert!(!whole());

    names(&two, "../../gone/objects\n");
    assert!(!whole());
    names(&two, "\"../../thr\\145e/objects\"\n");
    let error = objects_of(&home.join("one")).unwrap_err().to_string();
    assert!(error.contains("has a path in quotes"), "{error}");
    assert!(!whole());
    objects_of(&home.join("none")).unwrap_err();
}

/// A person may not push to the library, or has no reason to if nobody touched the submodule.
#[test]
fn what_the_refusal_says_helps_in_a_shallow_submodule_with_and_without_a_push() {
    let fixture = Fixture::shallow();
    let before = fixture.checked_out();
    let push_and_fetch = |error: &str| {
        let commands = error.split_once("push it to one with ").unwrap().1;
        let commands = commands.split_once(" after it; ").unwrap().0;
        let (push, fetch) = commands
            .split_once(", and in a shallow clone, which does not note that, run ")
            .unwrap();
        [push.to_owned(), fetch.to_owned()]
    };
    let commit = fixture.on_a_branch("sub");
    let error = fixture.check_after(&before).unwrap_err();
    assert!(error.contains(&commit), "{error}");
    let [push, fetch] = push_and_fetch(&error);
    fixture.follow(&push, "theirs");
    fixture.check_after(&before).unwrap_err();
    fixture.follow(&fetch, "theirs");
    fixture.check_after(&before).unwrap();

    // The settings of its repository name the files, which are gone.
    fs::remove_dir_all(fixture.worktree.join("sub/inner")).unwrap();
    let error = fixture.refused();
    assert!(error.contains(&before[1]), "{error}");
    let [_, fetch] = push_and_fetch(&error);
    fixture.follow(&fetch, "main");
    fixture.check().unwrap();
}

/// The names of the refs of the remote `a/b` look like those of the remote `a`.
#[test]
fn a_remote_whose_name_begins_with_that_of_another_one_proves_nothing_for_it() {
    let fixture = Fixture::new();
    let commit = fixture.on_a_branch("sub");
    let git = |args: &[&str]| fixture.git("sub", args);
    let inside = fixture.worktree.join("backup");
    let outside = fixture.path("backup");
    for place in [&inside, &outside] {
        git(&["init", "--quiet", "--bare", place.to_str().unwrap()]);
    }
    let set_url = |remote: &str, place: &Path| {
        let name = format!("remote.{remote}.url");
        git(&["config", &name, place.to_str().unwrap()]);
    };
    git(&["update-ref", "refs/remotes/a/b/mine", &commit]);
    set_url("a", &outside);
    fixture.check().unwrap();
    // One that sorts before and one after it, so that each `--glob` needs it.
    set_url("a/b", &inside);
    fixture.keeps("the submodule sub", &commit);
    set_url("z", &outside);
    fixture.keeps("the submodule sub", &commit);

    set_url("a/b", &outside);
    fixture.check().unwrap();
    // It can also be the branch `b/mine` of the other one.
    set_url("a", &inside);
    fixture.keeps("the submodule sub", &commit);
}

#[test]
fn a_commit_that_a_remote_has_can_be_found_again() {
    let fixture = Fixture::new();
    for sub in SUBMODULES {
        let commit = fixture.on_a_branch(sub);
        fixture.keeps(&format!("the submodule {sub}"), &commit);
        fixture.git(sub, &["push", "--quiet", "origin", "mine:theirs/mine"]);
        fixture.check().unwrap();
    }
}

/// The names of the refs are those of remotes, but nothing says that there is such a remote.
#[test]
fn a_remote_that_is_not_there_or_goes_with_the_worktree_proves_nothing() {
    let fixture = Fixture::new();
    let whose = "the submodule sub";
    let commit = fixture.on_a_branch("sub");
    let git = |args: &[&str]| fixture.git("sub", args);
    git(&["update-ref", "refs/remotes/backup/mine", &commit]);
    fixture.keeps(whose, &commit);

    git(&["config", "remote.backup.tagOpt", "--no-tags"]);
    fixture.keeps(whose, &commit);

    let git_dir = fixture.git_dir_of(".");
    // Nook deletes the temporary files of the task right after the worktree.
    let temporary = fixture.keeper();
    let temporary = task_dir::create(temporary.nook, temporary.project, temporary.id).unwrap();
    let outside = fixture.path("backup");
    for place in [
        fixture.worktree.join("backup"),
        git_dir.join("backup"),
        temporary.join("backup"),
        outside.clone(),
    ] {
        git(&["config", "remote.backup.url", place.to_str().unwrap()]);
        fixture.keeps(whose, &commit);
        fs::create_dir(&place).unwrap();
        fixture.keeps(whose, &commit);
        git(&["init", "--quiet", "--bare", place.to_str().unwrap()]);
        if place == outside {
            fixture.check().unwrap();
        } else {
            fixture.keeps(whose, &commit);
        }
    }

    // A push went to another address.
    let inside = git_dir.join("backup");
    let inside = inside.to_str().unwrap();
    git(&["config", "remote.backup.pushurl", inside]);
    fixture.keeps(whose, &commit);
    git(&["config", "--unset", "remote.backup.pushurl"]);
    fixture.check().unwrap();

    // One of its addresses goes.
    git(&["config", "--add", "remote.backup.url", inside]);
    fixture.keeps(whose, &commit);
}

#[test]
fn a_copy_that_borrows_its_objects_from_what_goes_proves_nothing() {
    let fixture = Fixture::new();
    fixture.fill_in(fixture.repo.path());
    let whose = "the submodule sub";
    let commit = fixture.on_a_branch("sub");
    let from = fixture.git_dir_of("sub");
    let make_whole = |repository: &Path, objects: &Path| {
        git(repository, &["repack", "--quiet", "-a", "-d"]);
        fs::remove_file(objects.join("info/alternates")).unwrap();
    };

    let backup = fixture.path("backup");
    let place = backup.to_str().unwrap();
    let clone = ["clone", "--quiet", "--bare", "--shared"];
    let clone = [&clone[..], &[from.to_str().unwrap(), place]].concat();
    git(fixture.home.path(), &clone);
    fixture.git("sub", &["remote", "add", "backup", place]);
    fixture.git("sub", &["fetch", "--quiet", "backup"]);
    fixture.keeps(whose, &commit);
    make_whole(&backup, &backup.join("objects"));
    fixture.check().unwrap();
    fixture.git("sub", &["remote", "remove", "backup"]);
    fixture.keeps(whose, &commit);

    let own = fixture.repo.path().join("sub");
    let objects = fixture.repo.path().join(".git/modules/sub/objects");
    fs::create_dir_all(objects.join("info")).unwrap();
    let borrowed = format!("{}\n", from.join("objects").display());
    fs::write(objects.join("info/alternates"), borrowed).unwrap();
    git(&own, &["branch", "theirs", &commit]);
    fixture.keeps(whose, &commit);
    make_whole(&own, &objects);
    fixture.check().unwrap();
}

#[test]
fn only_an_address_that_leads_somewhere_else_is_elsewhere() {
    let home = TempHome::new();
    let home = home.path().canonicalize().unwrap();
    for dir in [
        "going/there",
        "stays",
        "a:b",
        "short.git",
        "b.git",
        "c.git",
        "d.git",
        "e.git",
        "f.git",
        "g.git",
        "h.git",
        "a%62",
        "ab",
    ] {
        git(&home, &["init", "--quiet", "--bare", &format!("./{dir}")]);
    }
    for dir in ["with-files", "files.git"] {
        git(&home, &["init", "--quiet", dir]);
    }
    for dir in ["b", "d", "f", "g/.git", "h"] {
        fs::create_dir_all(home.join(dir)).unwrap();
    }
    for (to, link) in [
        ("going", "link"),
        ("going/there", "b/.git"),
        ("going/there", "c"),
        // Its branch is not there yet, or it is broken.
        ("nowhere", "h/HEAD"),
    ] {
        symlink(home.join(to), home.join(link)).unwrap();
    }
    // Git follows it.
    let pointer = format!("gitdir: {}\n", home.join("going/there").display());
    for file in ["d/.git", "e"] {
        fs::write(home.join(file), &pointer).unwrap();
    }
    let going = [home.join("none"), home.join("going")];
    let at = |path: &str| home.join(path).to_str().unwrap().to_owned();
    let depth = env::current_dir().unwrap().components().count();
    let relative = format!("{}{}", "../".repeat(depth), &at("stays")[1..]);
    assert!(Path::new(&relative).join("HEAD").exists());
    for (url, expected) in [
        ("https://example.com/library".to_owned(), true),
        ("git@example.com:me/library".to_owned(), true),
        (at("stays"), true),
        (at("with-files"), true),
        (at("a:b"), true),
        (format!("file://{}", at("stays")), true),
        (at("going"), false),
        (at("going/there"), false),
        (at("link/there"), false),
        (format!("file://{}", at("going/there")), false),
        // Git adds what is missing, but takes what is there first.
        (at("short"), true),
        (at("files"), true),
        (at("b"), false),
        (at("c"), false),
        (at("gone"), false),
        (relative, false),
        ("./a:b".to_owned(), false),
        // It is not clear which one Git uses if a file is there.
        (at("d"), false),
        (at("e"), false),
        // Git goes on where a directory is no repository.
        (at("f"), true),
        (at("g"), true),
        (at("h"), false),
        // Git reads this as `ab`, but only with a protocol.
        (at("a%62"), true),
        (format!("file://{}", at("a%62")), false),
        // A program takes the rest.
        ("codecommit::eu-west-1://library".to_owned(), true),
        ("gcrypt::https://example.com/library".to_owned(), true),
        (format!("gcrypt::{}", at("stays")), false),
        (format!("gcrypt::file://{}", at("stays")), false),
        ("ext::sh -c x:y".to_owned(), false),
        ("ext::sh -c curl%20https://x".to_owned(), false),
        ("ext:://x".to_owned(), false),
        ("git@[2001:db8::1]:library".to_owned(), true),
    ] {
        assert_eq!(is_elsewhere(&url, &going), expected, "{url}");
    }
}

#[test]
fn a_commit_that_a_submodule_of_the_repository_has_can_be_found_again() {
    let fixture = Fixture::new();
    fixture.fill_in(fixture.repo.path());
    // It has no commit that could be read, and is one more to look at.
    let broken = fixture.repo.path().join(".git/modules/broken");
    fs::create_dir_all(broken.join("objects")).unwrap();
    for sub in SUBMODULES {
        let whose = format!("the submodule {sub}");
        let commit = fixture.on_a_branch(sub);
        let own = fixture.repo.path().join(sub);
        let bring = ["fetch", "--quiet"];
        let from = fixture.git_dir_of(sub);
        git(
            &own,
            &[&bring[..], &[from.to_str().unwrap(), "mine"]].concat(),
        );
        // Git deletes it there some day, because nothing names it.
        fixture.keeps(&whose, &commit);

        git(&own, &["branch", "theirs", &commit]);
        fixture.check().unwrap();
        git(&own, &["branch", "--quiet", "-D", "theirs"]);
        fixture.keeps(&whose, &commit);

        let before = git(&own, &["rev-parse", "HEAD"]);
        git(&own, &["checkout", "--quiet", "--detach", &commit]);
        fixture.check().unwrap();
        // Its reflog forgets.
        git(&own, &["checkout", "--quiet", "--detach", &before]);
        fixture.keeps(&whose, &commit);
        fixture.git(sub, &["update-ref", "-d", "refs/heads/mine"]);
        fixture.check().unwrap();
    }
}

#[test]
fn each_commit_has_to_be_somewhere_else() {
    let fixture = Fixture::new();
    fixture.fill_in(fixture.repo.path());
    let [outer, inner] = SUBMODULES.map(|sub| fixture.on_a_branch(sub));
    let bring = |sub: &str| {
        let from = fixture.git_dir_of(sub);
        let fetch = ["fetch", "--quiet", from.to_str().unwrap(), "mine:mine"];
        git(&fixture.repo.path().join(sub), &fetch);
    };
    fixture.keeps("the submodule sub", &outer);
    bring("sub");
    fixture.keeps("the submodule sub/inner", &inner);
    bring("sub/inner");
    fixture.check().unwrap();

    // One of two in the same submodule.
    let other = fixture.commit("sub", "another one");
    fixture.git("sub", &["update-ref", "refs/heads/other", &other]);
    let error = fixture.refused();
    assert!(error.contains(&format!("{other}, ")), "{error}");
}

/// Git forgets what is checked out in a worktree of a submodule once its directory is gone.
#[test]
fn what_is_checked_out_in_the_worktree_itself_proves_nothing() {
    let fixture = Fixture::new();
    fixture.fill_in(fixture.repo.path());
    let own = fixture.repo.path().join("sub");
    let sub = fixture.worktree.join("sub");
    fs::remove_dir_all(&sub).unwrap();
    fs::remove_dir_all(fixture.git_dir_of(".").join(MODULES)).unwrap();
    let add = ["worktree", "add", "--quiet", "--detach"];
    git(&own, &[&add[..], &[sub.to_str().unwrap()]].concat());
    let commit = fixture.commit("sub", "mine");
    fixture.check().unwrap();

    fixture.git("sub", &["checkout", "--quiet", "--detach", &commit]);

    fixture.keeps("the submodule sub", &commit);
    git(&own, &["branch", "mine", &commit]);
    fixture.check().unwrap();
}

#[test]
fn a_submodule_that_has_its_repository_in_itself_is_looked_at() {
    let fixture = Fixture::new();
    let (sub, modules) = (
        fixture.worktree.join("sub"),
        fixture.git_dir_of(".").join(MODULES),
    );
    // As when somebody cloned it by hand. The one in it is in its Git directory.
    fs::remove_file(sub.join(".git")).unwrap();
    fs::rename(modules.join("sub"), sub.join(".git")).unwrap();
    fs::write(sub.join("inner/.git"), "gitdir: ../.git/modules/inner\n").unwrap();
    for (config, files) in [
        ("sub/.git/config", &sub),
        ("sub/.git/modules/inner/config", &sub.join("inner")),
    ] {
        let set = ["config", "--file", config, "core.worktree"];
        fixture.git(".", &[&set[..], &[files.to_str().unwrap()]].concat());
    }
    assert!(fixture.git_dir_of("sub/inner").starts_with(&sub));
    fixture.check().unwrap();
    for name in SUBMODULES {
        let commit = fixture.on_a_branch(name);
        fixture.keeps(&format!("the submodule {name}"), &commit);
        fixture.git(name, &["update-ref", "-d", "refs/heads/mine"]);
    }

    // The files of the inner one go, and its repository stays.
    let commit = fixture.on_a_branch("sub/inner");
    let repository = fixture.git_dir_of("sub/inner");
    fs::remove_dir_all(sub.join("inner")).unwrap();
    let whose = format!("the repository {} of a submodule", repository.display());
    fixture.keeps(&whose, &commit);
}

#[test]
fn a_repository_that_is_left_of_a_submodule_is_looked_at() {
    let fixture = Fixture::new();
    let modules = fixture.git_dir_of(".").join(MODULES);
    let commit = fixture.on_a_branch("sub");
    fixture.git(".", &["submodule", "--quiet", "deinit", "--force", "sub"]);
    // The name of a submodule can have slashes.
    let place = modules.join("libs/some/sub");
    fs::create_dir_all(place.parent().unwrap()).unwrap();
    fs::rename(modules.join("sub"), &place).unwrap();
    let place = place.canonicalize().unwrap();
    let whose = |place: &Path| format!("the repository {} of a submodule", place.display());
    fixture.keeps(&whose(&place), &commit);

    let git = |args: &[&str]| {
        let git_dir = place.to_str().unwrap();
        let options = ["--git-dir", git_dir, "--work-tree", git_dir];
        git(&place, &[&options[..], args].concat())
    };
    git(&["update-ref", "-d", "refs/heads/mine"]);
    fixture.check().unwrap();

    // Nobody compares its index with anything else.
    let blob = git(&["hash-object", "-w", "HEAD"]);
    let entry = format!("100644,{blob},file");
    git(&["update-index", "--cacheinfo", &entry]);
    let error = fixture.refused();
    let says = format!(
        "nobody can tell whether everything in {} is somewhere else too: it has staged changes \
         that are not committed; {}",
        whose(&place),
        fixture.give_up()
    );
    assert!(error.ends_with(&says), "{error}");
    // One that cannot be looked up can have staged changes too.
    let index = place.join("index");
    fs::remove_file(&index).unwrap();
    symlink("index", &index).unwrap();
    let error = fixture.refused();
    let says = format!("could not find out whether {} is there", index.display());
    assert!(error.contains(&says), "{error}");
    // As in a clone in which nothing was ever checked out.
    fs::remove_file(&index).unwrap();
    fixture.check().unwrap();

    // Only the link goes with the worktree.
    let aside = fixture.path("aside");
    fs::rename(&place, &aside).unwrap();
    symlink(&aside, &place).unwrap();
    fs::remove_file(aside.join("logs/HEAD")).unwrap();
    fixture.check().unwrap();
}

/// A repository has a directory with this name, too.
#[test]
fn a_submodule_can_be_called_objects() {
    let fixture = Fixture::new();
    let modules = fixture.git_dir_of(".").join(MODULES);
    let commit = fixture.on_a_branch("sub");
    fixture.git(".", &["submodule", "--quiet", "deinit", "--force", "sub"]);
    fs::create_dir(modules.join("lib")).unwrap();
    let place = modules.join("lib/objects");
    fs::rename(modules.join("sub"), &place).unwrap();
    let place = place.canonicalize().unwrap();
    fixture.keeps(
        &format!("the repository {} of a submodule", place.display()),
        &commit,
    );

    let delete = format!("{} update-ref -d refs/heads/mine", git_in(&place));
    fixture.follow(&delete, "");
    fixture.check().unwrap();
}

#[test]
fn the_worktree_stays_if_nobody_can_tell_and_the_reason_says_why() {
    let fixture = Fixture::new();
    for sub in SUBMODULES {
        let git_dir = fixture.git_dir_of(sub);
        let refused = |why: &str| {
            let error = fixture.refused();
            let says = format!(
                "because nobody can tell whether everything in the submodule {sub} is somewhere \
                 else too: {why}"
            );
            assert!(error.contains(&says), "{error}\n{says}");
            let give_up = fixture.give_up();
            assert!(error.ends_with(&format!("; {give_up}")), "{error}");
        };

        let (log, aside) = (git_dir.join("logs/HEAD"), fixture.path("aside"));
        fs::rename(&log, &aside).unwrap();
        refused("it has no reflog, ");
        fs::rename(&aside, &log).unwrap();
        fixture.check().unwrap();

        let linked = fixture.path("linked");
        let linked = linked.to_str().unwrap();
        fixture.git(sub, &["worktree", "add", "--quiet", "--detach", linked]);
        refused("it has worktrees of its own; ");
        fixture.git(sub, &["worktree", "remove", linked]);
        fixture.check().unwrap();

        let broken = git_dir.join("refs/heads/broken");
        fs::write(&broken, format!("{}\n", "c0de".repeat(10))).unwrap();
        refused("git rev-list ");
        fs::remove_file(&broken).unwrap();
        fixture.check().unwrap();

        let pointer = fixture.worktree.join(sub).join(".git");
        fs::rename(&pointer, &aside).unwrap();
        let git = TaskGit::open(&fixture.worktree, fixture.path("index")).unwrap();
        let refused = || {
            let error = describe(&check(&git, &[sub.into()], &[], None).unwrap_err());
            let says = format!("everything in the submodule {sub} is somewhere else too: git ");
            assert!(error.contains(&says), "{error}");
        };
        fs::write(&pointer, "gitdir: nowhere\n").unwrap();
        refused();
        fs::remove_file(&pointer).unwrap();
        // Git alone would take the repository around it.
        fs::create_dir(&pointer).unwrap();
        refused();
        fs::remove_dir(&pointer).unwrap();
        check(&git, &[sub.into()], &[], None).expect("it is gone, and its repository has nothing");
        fs::rename(&aside, &pointer).unwrap();
    }
}

#[test]
fn only_what_is_certain_is_for_a_person() {
    let fixture = Fixture::new();
    let git_dir = fixture.git_dir_of("sub");
    let is_for_a_person = |why: &str| {
        let git = TaskGit::open(&fixture.worktree, fixture.path("index")).unwrap();
        let submodules = git.submodules().unwrap();
        let checked = check(&git, &submodules, &[], Some(fixture.keeper()));
        let error = checked.unwrap_err();
        assert!(describe(&error).contains(why), "{error}");
        matches!(error, Error::Refused { .. })
    };

    let commit = fixture.on_a_branch("sub");
    assert!(is_for_a_person("has the commit "));
    fixture.git("sub", &["update-ref", "-d", "refs/heads/mine", &commit]);

    let (log, aside) = (git_dir.join("logs/HEAD"), fixture.path("aside"));
    fs::rename(&log, &aside).unwrap();
    assert!(is_for_a_person("it has no reflog, "));
    fs::rename(&aside, &log).unwrap();

    let linked = fixture.path("linked");
    let linked = linked.to_str().unwrap();
    fixture.git("sub", &["worktree", "add", "--quiet", "--detach", linked]);
    assert!(is_for_a_person("it has worktrees of its own; "));
    fixture.git("sub", &["worktree", "remove", linked]);

    let file = fixture.worktree.join("sub/file");
    fs::write(&file, "staged\n").unwrap();
    fixture.git("sub", &["add", "file"]);
    assert!(is_for_a_person("it has staged changes "));
    fixture.git("sub", &["reset", "--quiet", "--hard"]);

    let lent = fixture.git_dir_of(".").join("lent");
    fs::create_dir(&lent).unwrap();
    let borrowed = fixture.borrow(&git_dir, &format!("{}\n", lent.display()));
    assert!(is_for_a_person(" needs the objects in "));
    fixture.borrow(&git_dir, "\"quoted\"\n");
    assert!(is_for_a_person(" has a path in quotes"));
    fs::remove_file(borrowed).unwrap();

    let keeper = fixture.keeper();
    let temporary = task_dir::create(keeper.nook, keeper.project, keeper.id).unwrap();
    let (objects, elsewhere) = (git_dir.join("objects"), temporary.join("objects"));
    fs::rename(&objects, &elsewhere).unwrap();
    symlink(&elsewhere, &objects).unwrap();
    assert!(is_for_a_person("goes with the temporary files of the task"));
    fs::remove_file(&objects).unwrap();
    fs::rename(&elsewhere, &objects).unwrap();
    fixture.check().unwrap();

    // Git fails, and that can be over in a moment.
    let broken = git_dir.join("refs/heads/broken");
    fs::write(&broken, format!("{}\n", "c0de".repeat(10))).unwrap();
    assert!(!is_for_a_person("git rev-list "));
    fs::remove_file(&broken).unwrap();
    // A link to itself cannot be read, also by root. Git is silent about the first two.
    fixture.git("sub", &["update-ref", "refs/heads/other", "HEAD"]);
    // In the other format, everything is in there.
    fs::create_dir(git_dir.join("reftable")).unwrap();
    fs::write(git_dir.join("reftable/tables.list"), "").unwrap();
    for name in [
        "refs/heads/other",
        "logs/refs/heads/other",
        "reftable/tables.list",
        "index",
    ] {
        let file = git_dir.join(name);
        fs::rename(&file, &aside).unwrap();
        symlink(file.file_name().unwrap(), &file).unwrap();
        assert!(!is_for_a_person(name));
        fs::remove_file(&file).unwrap();
        fs::rename(&aside, &file).unwrap();
        fixture.check().unwrap();
    }
    let index = git_dir.join("index");
    fs::copy(&index, &aside).unwrap();
    fs::write(&index, "broken").unwrap();
    assert!(!is_for_a_person("git diff-index "));
    fs::rename(&aside, &index).unwrap();

    // Others can have the commit, but not every one of them can be asked.
    fixture.on_a_branch("sub");
    assert!(is_for_a_person("has the commit "));
    let other = fixture.repo.path().join(".git/modules/sub");
    let broken = other.join("refs/heads/broken");
    fs::write(&broken, format!("{}\n", "c0de".repeat(10))).unwrap();
    assert!(!is_for_a_person("; not every one was read: git rev-list "));
    fs::remove_file(&broken).unwrap();
    let modules = fixture.repo.path().join(".git/modules");
    fs::rename(&modules, &aside).unwrap();
    symlink("modules", &modules).unwrap();
    assert!(!is_for_a_person("; not every one was read: "));
    fs::remove_file(&modules).unwrap();
    fs::rename(&aside, &modules).unwrap();
    assert!(is_for_a_person("has the commit "));
}

/// The start of a task notes them, and a commit that they lead to is not lost.
#[test]
fn what_leads_to_no_commit_is_told_from_what_cannot_be_read() {
    let fixture = Fixture::new();
    let repository = fixture.git_dir_of("sub");
    let head = fixture.git("sub", &["rev-parse", "HEAD"]);
    let missing = "c0de".repeat(10);
    let found = |before: &[&String]| {
        let before: Vec<_> = before.iter().map(|&commit| commit.clone()).collect();
        led_to(&before, &repository)
    };
    assert_eq!(found(&[]).unwrap(), HashSet::new());
    assert_eq!(found(&[&missing]).unwrap(), HashSet::new());
    let only_head = HashSet::from([head.clone()]);
    assert_eq!(found(&[&missing, &head]).unwrap(), only_head);
    fs::remove_file(repository.join("HEAD")).unwrap();
    found(&[&head]).unwrap_err();
}

/// Git looks for `.git` in it first, and what is there can be another repository.
#[test]
fn a_repository_is_not_clear_if_a_place_before_it_cannot_be_looked_at() {
    let home = TempHome::new();
    let bare = home.path().join("bare");
    git(home.path(), &["init", "--quiet", "--bare", "bare"]);
    let found = || repository_at(bare.to_str().unwrap());
    assert_eq!(found(), Some(bare.clone()));

    // A link to itself cannot be followed, also by root.
    symlink(".git", bare.join(".git")).unwrap();

    assert_eq!(found(), None);
}

#[test]
fn a_directory_that_cannot_be_read_is_not_taken_for_an_empty_one() {
    let home = TempHome::new();
    let none = home.path().join("none");
    assert_eq!(dirs_in(&none).unwrap(), Vec::<PathBuf>::new());
    fs::write(&none, "").unwrap();
    assert!(dirs_in(&none).is_err());
}

/// Git fetches a commit that is missing in a repository that says so, with a program that its
/// settings name.
#[test]
fn no_program_of_a_submodule_runs_and_nothing_is_fetched() {
    let fixture = Fixture::new();
    fixture.fill_in(fixture.repo.path());
    let (program, ran) = (fixture.path("program"), fixture.path("ran"));
    let script = format!("#!/bin/sh\ntouch '{}'\nexit 1\n", ran.display());
    write_executable(&program, &script);
    let program = program.to_str().unwrap();
    let worktree = fixture.worktree.join("sub");
    let own = fixture.repo.path().join("sub");
    for dir in [&worktree, &own] {
        let url = fixture.path("outer");
        for (name, value) in [
            ("core.repositoryFormatVersion", "1"),
            ("extensions.partialClone", "origin"),
            ("remote.origin.url", url.to_str().unwrap()),
            ("remote.origin.uploadpack", program),
            ("core.fsmonitor", program),
            ("core.pager", program),
            ("diff.external", program),
            ("filter.agent.clean", program),
        ] {
            git(dir, &["config", name, value]);
        }
        let git_dir = git(dir, &["rev-parse", "--absolute-git-dir"]);
        let info = Path::new(&git_dir).join("info");
        fs::create_dir_all(&info).unwrap();
        fs::write(info.join("attributes"), "* filter=agent\n").unwrap();
    }
    fs::write(worktree.join("file"), "y\n").unwrap();
    let commit = fixture.on_a_branch("sub");
    let _ = fs::remove_file(&ran);
    fixture.keeps("the submodule sub", &commit);
    assert!(!ran.exists());
    // What the setup brought in is looked for in there, too.
    fixture.check_after(&fixture.checked_out()).unwrap_err();
    fixture.named();
    assert!(!ran.exists());

    let missing = format!("{}\n", "c0de".repeat(10));
    for dir in [&own, &worktree] {
        let git_dir = git(dir, &["rev-parse", "--absolute-git-dir"]);
        fs::write(Path::new(&git_dir).join("refs/heads/missing"), &missing).unwrap();
        let _ = fs::remove_file(&ran);
        fixture.refused();
        assert!(!ran.exists());
    }
    let _ = crate::repository::git::git(&worktree, ["rev-list", "--all"]).output();
    assert!(ran.exists(), "git alone runs it");
}

#[test]
fn a_commit_in_a_submodule_keeps_a_worktree_whose_directory_is_gone() {
    let fixture = Fixture::new();
    // Another worktree, a file, and a directory that is none do not matter.
    let other = fixture.path("other");
    let add = ["worktree", "add", "--quiet", other.to_str().unwrap()];
    fixture.repo.git(&add);
    fixture.fill_in(&other);
    let sub = other.join("sub");
    let theirs = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "theirs"];
    let theirs = git(&sub, &theirs);
    git(&sub, &["branch", "theirs", &theirs]);
    let worktrees = fixture.repo.path().join(".git/worktrees");
    fs::write(worktrees.join("a file"), "").unwrap();
    fs::create_dir(worktrees.join("a directory")).unwrap();
    let repository = fixture.git_dir_of("sub").canonicalize().unwrap();
    let commit = fixture.on_a_branch("sub");

    let error = fixture.remove_gone().unwrap_err().to_string();

    let says = format!(
        "because the repository {} of a submodule has the commit {commit}, ",
        repository.display()
    );
    assert!(error.contains(&says), "{error}");
    assert!(fixture.is_listed());
    let git_dir = ["--git-dir", repository.to_str().unwrap()];
    let work_tree = ["--work-tree", "."];
    let delete = ["update-ref", "-d", "refs/heads/mine"];
    git(&repository, &[&git_dir[..], &work_tree, &delete].concat());

    let removed = remove_gone(fixture.repo.path(), &fixture.worktree, &[], None);

    assert_eq!(removed.unwrap(), None);
    assert!(!fixture.is_listed());
    assert!(!repository.exists());
    assert_eq!(git(&sub, &["rev-parse", "theirs"]), theirs);
}

/// As on a full disk, where the worktree cannot be moved away first.
#[tokio::test]
async fn a_worktree_with_submodules_goes_also_if_it_cannot_be_moved_away() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.nook.root()).unwrap();
    fs::write(fixture.nook.root().join("tmp"), "").unwrap();
    let git_dir = fixture.git_dir_of(".");
    let mut store = EventStore::create(&fixture.nook, &fixture.project).unwrap();
    store.create_task(|_| created("nook/1")).unwrap();

    let remove = move || {
        let (repo, worktree) = (fixture.repo.path(), &fixture.worktree);
        let removed = away::remove(repo, worktree, fixture.keeper(), &["--force"]);
        assert_eq!(removed.unwrap(), None);
        assert!(!worktree.exists() && !git_dir.exists());
    };
    spawn_blocking(remove).await.unwrap();
}
