use std::env;
use std::os::unix::fs::symlink;
use std::process::Command;

use nook_test_support::{TempHome, TestRepo, git, isolate_git, write_executable};

use super::*;
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::task::TaskId;
use crate::task_dir;
use crate::task_git::fixture::{ALLOW_FILES, SUBMODULES};
use crate::worktree::away;

/// A worktree of a repository with the submodule `sub`, which has the submodule `inner`. Both are
/// filled in, and their remotes are the directories `outer` and `inner`.
pub(crate) struct Fixture {
    home: TempHome,
    nook: NookDir,
    project: ProjectName,
    pub(crate) repo: TestRepo,
    pub(crate) worktree: PathBuf,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let home = TempHome::new();
        let library = |name: &str| {
            let library = TestRepo::init(home.path().join(name));
            library.write("file", "x\n");
            library
        };
        let add = |repo: &TestRepo, library: &TestRepo, path: &str| {
            let library = library.path().to_str().unwrap();
            let add = ["submodule", "--quiet", "add", library, path];
            repo.git(&[&ALLOW_FILES[..], &add].concat());
        };
        let (inner, outer) = (library("inner"), library("outer"));
        inner.commit("a library");
        add(&outer, &inner, "inner");
        outer.commit("a library with another one");
        let repo = TestRepo::init(home.path().join("repo"));
        add(&repo, &outer, "sub");
        repo.commit("initial commit");
        let worktree = home.path().join("worktree");
        repo.git(&["worktree", "add", "--quiet", worktree.to_str().unwrap()]);
        let fixture = Self {
            nook: NookDir::new(home.nook_dir()),
            project: "app".parse().unwrap(),
            home,
            repo,
            worktree,
        };
        fixture.fill_in(&fixture.worktree);
        fixture
    }

    /// One whose submodules are shallow and are filled in again, at commits that are not the tip
    /// of a branch of their remotes. The repository itself has none of them filled in.
    fn shallow() -> Self {
        let fixture = Self::new();
        let make_shallow = |repo: &TestRepo, name: &str, library: &str| {
            let url = format!("file://{}", fixture.path(library).display());
            for (setting, value) in [("url", &*url), ("shallow", "true")] {
                let setting = format!("submodule.{name}.{setting}");
                repo.git(&["config", "--file", ".gitmodules", &setting, value]);
            }
            repo.commit("make it shallow")
        };
        let library = |name: &str| TestRepo::init(fixture.path(name));
        let outer = make_shallow(&library("outer"), "inner", "inner");
        fixture.repo.git(&["-C", "sub", "pull", "--quiet"]);
        assert_eq!(fixture.repo.git(&["-C", "sub", "rev-parse", "HEAD"]), outer);
        let base = make_shallow(&fixture.repo, "sub", "outer");
        for name in ["inner", "outer"] {
            library(name).write("later", "x\n").commit("a later one");
        }
        fs::remove_dir_all(fixture.repo.path().join(".git/modules")).unwrap();

        fixture.git(".", &["submodule", "--quiet", "deinit", "--force", "--all"]);
        fs::remove_dir_all(fixture.git_dir_of(".").join(MODULES)).unwrap();
        fixture.git(".", &["reset", "--quiet", "--hard", &base]);
        fixture.fill_in(&fixture.worktree);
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

    fn named(&self) -> BTreeSet<String> {
        named(&self.worktree, self.path("index")).unwrap()
    }

    pub(crate) fn fill_in(&self, worktree: &Path) {
        assert!(worktree.starts_with(self.home.path()));
        let fill_in = ["submodule", "--quiet", "update", "--init", "--recursive"];
        git(worktree, &[&ALLOW_FILES[..], &fill_in].concat());
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    /// Git in the directory `dir` of the worktree.
    pub(crate) fn git(&self, dir: &str, args: &[&str]) -> String {
        git(&self.worktree.join(dir), args)
    }

    pub(crate) fn git_dir_of(&self, dir: &str) -> PathBuf {
        self.git(dir, &["rev-parse", "--absolute-git-dir"]).into()
    }

    /// A commit in the submodule `sub` that has no name there.
    fn commit(&self, sub: &str, message: &str) -> String {
        self.git(
            sub,
            &["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", message],
        )
    }

    /// A commit in the submodule `sub` that only a branch there has.
    pub(crate) fn on_a_branch(&self, sub: &str) -> String {
        let commit = self.commit(sub, "on a branch");
        self.git(sub, &["update-ref", "refs/heads/mine", &commit]);
        commit
    }

    fn keeper(&self) -> Keeper<'_> {
        Keeper {
            nook: &self.nook,
            project: &self.project,
            whose: TaskId::new(1).unwrap().into(),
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

    pub(crate) fn is_listed(&self) -> bool {
        let list = self.repo.git(&["worktree", "list", "--porcelain"]);
        list.contains("refs/heads/worktree")
    }

    /// Runs `command`, which a message names, somewhere else than in the worktree.
    pub(crate) fn follow(&self, command: &str, branch: &str) {
        let command = command.replace("<remote>", "origin");
        let command = command.replace("<branch>", branch);
        let mut shell = Command::new("/bin/sh");
        shell.args(["-c", &command]).current_dir(self.home.path());
        let output = crate::spawn::output(isolate_git(&mut shell)).unwrap();
        assert!(output.status.success(), "{command}: {output:?}");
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
             {newest} and 1 more, and Nook knows of no remote and no submodule of the repository \
             that has it too; if no branch of a remote has it, push it to one with {git} push \
             <remote> {newest}:refs/heads/<branch>, and in a shallow clone, which does not note \
             that, run {git} fetch --unshallow <remote> <branch>:refs/remotes/<remote>/<branch> \
             after it; or if you do not need it, remove the worktree with git worktree remove \
             --force, without the teardown"
        )
    );
}

#[test]
fn a_path_is_one_word_of_the_shell_whatever_it_has() {
    for path in ["/a b/$HOME", "/it's/`x`/\"y\"/\\"] {
        let command = format!("printf %s {}", quoted(path));
        let output = crate::spawn::output(Command::new("/bin/sh").args(["-c", &command]));
        assert_eq!(String::from_utf8(output.unwrap().stdout).unwrap(), path);
    }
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
    let temporary = task_dir::create(temporary.nook, temporary.project, temporary.whose).unwrap();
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
    for dir in ["going/there", "stays", "a:b", "short.git", "b.git", "c.git"] {
        git(&home, &["init", "--quiet", "--bare", &format!("./{dir}")]);
    }
    for dir in ["with-files", "files.git"] {
        git(&home, &["init", "--quiet", dir]);
    }
    fs::create_dir(home.join("b")).unwrap();
    for (to, link) in [
        ("going", "link"),
        ("going/there", "b/.git"),
        ("going/there", "c"),
    ] {
        symlink(home.join(to), home.join(link)).unwrap();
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
         that are not committed",
        whose(&place)
    );
    assert!(error.ends_with(&says), "{error}");
    // As in a clone in which nothing was ever checked out.
    fs::remove_file(place.join("index")).unwrap();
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
    let _ = crate::git::git(&worktree, ["rev-list", "--all"]).output();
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

/// Git refuses a worktree that is locked.
#[test]
fn the_repositories_stay_where_they_are_if_git_does_not_remove_the_worktree() {
    let fixture = Fixture::new();
    let repository = fixture.git_dir_of("sub");
    let worktree = fixture.worktree.to_str().unwrap();
    fixture.repo.git(&["worktree", "lock", worktree]);

    let error = fixture.remove_gone().unwrap_err().to_string();

    assert!(error.contains("locked"), "{error}");
    assert!(repository.join("HEAD").exists());
}

/// As on a full disk, where the worktree cannot be moved away first.
#[test]
fn a_worktree_with_submodules_goes_also_if_it_cannot_be_moved_away() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.nook.root()).unwrap();
    fs::write(fixture.nook.root().join("tmp"), "").unwrap();
    let git_dir = fixture.git_dir_of(".");
    let worktree = &fixture.worktree;
    let remove = || away::remove(fixture.repo.path(), worktree, &git_dir, fixture.keeper());
    let name = worktree.to_str().unwrap();
    fixture.repo.git(&["worktree", "lock", name]);
    remove().unwrap_err();
    fixture.check().unwrap();
    fixture.repo.git(&["worktree", "unlock", name]);

    assert_eq!(remove().unwrap(), None);

    assert!(!worktree.exists() && !git_dir.exists());
}

/// Nook can be killed while Git deletes one file after the other.
#[test]
fn a_removal_that_was_cut_short_goes_on() {
    let fixture = Fixture::new();
    let git_dir = fixture.git_dir_of(".");
    let cut_short = without_modules(&git_dir, || {
        assert!(!git_dir.join(MODULES).exists(), "nobody takes it for whole");
        fs::remove_dir_all(git_dir.join("nook-modules/sub/refs")).unwrap();
        Ok(())
    });
    cut_short.unwrap();

    assert_eq!(fixture.remove_gone().unwrap(), None);

    assert!(!fixture.is_listed());
    assert!(!git_dir.exists());
}
