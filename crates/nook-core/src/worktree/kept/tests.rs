use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::process::Command;

use nook_test_support::{git, isolate_git};

use super::*;
use crate::task_git::TaskGit;
use crate::task_git::fixture::SUBMODULES;
use crate::worktree::protocol::Problems;
use crate::worktree::rest::LEFT;
use crate::worktree::submodules::tests::Fixture;
use crate::worktree::submodules::{look, remove_gone};

/// How [`there`] says why something is kept.
const SEE: &str = ", because a commit in a submodule may be nowhere else, see nook-kept.txt in \
                   there; delete that yourself once you need nothing in it";

impl Fixture {
    /// Where the worktree itself is kept the time `number`.
    fn beside(&self, number: usize) -> PathBuf {
        self.path(&format!(".nook-kept/{}/{number}", self.name()))
    }

    /// Where its repositories are if they cannot be with it.
    fn in_repository(&self, number: usize) -> PathBuf {
        let name = format!("nook-kept/{}/{number}", self.name());
        self.common_dir().join(name)
    }

    fn common_dir(&self) -> PathBuf {
        self.repo.path().canonicalize().unwrap().join(".git")
    }

    fn name(&self) -> &str {
        self.worktree.file_name().unwrap().to_str().unwrap()
    }

    /// Keeps the worktree because of what is found in it.
    fn keep(&self) -> Result<String, String> {
        let git = TaskGit::open(&self.worktree, self.path("index")).unwrap();
        let doubts = look(&git, &git.submodules().unwrap(), &[], None);
        let dirs = (git.git_dir(), git.common_dir());
        let kept = keep(self.repo.path(), &self.worktree, dirs, doubts);
        kept.map_err(|error| describe(&error))
    }

    /// As when a person cleans the task again.
    fn go_on(&self) -> Result<Option<String>, String> {
        let gone = remove_gone(self.repo.path(), &self.worktree, &[], None);
        gone.map_err(|error| error.to_string())
    }

    /// Keeps the worktree, which fails once its directory is moved. Then the way is free again.
    fn keep_until_it_is_moved(&self) -> String {
        let blocks = [self.worktree.join(ASIDE), self.common_dir().join(IN_COMMON)];
        for file in &blocks {
            fs::write(file, "").unwrap();
        }
        let error = self.keep().unwrap_err();
        fs::remove_file(self.beside(1).join(ASIDE)).unwrap();
        fs::remove_file(&blocks[1]).unwrap();
        assert!(!self.worktree.exists() && self.is_listed());
        error
    }

    fn there(&self) -> Option<String> {
        there(self.repo.path(), &self.worktree)
    }

    /// The worktree again, as after a retry.
    fn restore(&self) {
        let worktree = self.worktree.to_str().unwrap();
        let add = ["worktree", "add", "--quiet", worktree, "worktree"];
        self.repo.git(&add);
        self.fill_in(&self.worktree);
    }

    /// Follows what `kept` says about the `commit`, and asserts that the `library` has it then.
    fn push(&self, kept: &str, library: &str, commit: &str) {
        let end = format!("push <remote> {commit}:refs/heads/<branch>");
        let (before, _) = kept.split_once(&end).unwrap();
        let (_, git_in) = before.rsplit_once("; to push it, run ").unwrap();
        self.follow(&format!("{git_in}{end}"), "saved");
        let saved = git(&self.path(library), &["rev-parse", "refs/heads/saved"]);
        assert_eq!(saved, commit);
    }

    /// Makes the submodule `sub` have its repository in itself, and that of the one in it.
    fn embed(&self) {
        let sub = self.worktree.join("sub");
        let modules = self.git_dir_of(".").join(MODULES);
        fs::remove_file(sub.join(".git")).unwrap();
        fs::rename(modules.join("sub"), sub.join(".git")).unwrap();
        fs::write(sub.join("inner/.git"), "gitdir: ../.git/modules/inner\n").unwrap();
        for (config, files) in [
            ("sub/.git/config", &sub),
            ("sub/.git/modules/inner/config", &sub.join("inner")),
        ] {
            let set = ["config", "--file", config, "core.worktree"];
            self.git(".", &[&set[..], &[files.to_str().unwrap()]].concat());
        }
    }
}

/// The directory in that of the repository that has everything that is kept there.
const IN_COMMON: &str = "nook-kept";

/// Asserts that Git does nothing in `dir`, and that the file which it names there says where the
/// note in `place` is.
fn assert_leads_to_the_note(dir: &Path, place: &Path) {
    let mut command = Command::new("git");
    command.args(["reset", "--hard"]).current_dir(dir);
    let output = crate::spawn::output(isolate_git(&mut command)).unwrap();
    assert!(!output.status.success(), "{output:?}");
    let error = String::from_utf8(output.stderr).unwrap();
    let file = dir.canonicalize().unwrap().join(".git");
    assert!(error.contains(file.to_str().unwrap()), "{error}");
    let says = fs::read_to_string(file).unwrap();
    let note = format!(" See {}\n", place.join(NOTE).display());
    assert!(says.ends_with(&note), "{says}");
}

#[test]
fn everything_is_moved_next_to_the_worktree_and_the_commit_can_be_pushed_from_there() {
    for (sub, library) in SUBMODULES.into_iter().zip(["outer", "inner"]) {
        let fixture = Fixture::new();
        let commit = fixture.on_a_branch(sub);
        let repository = fixture.git_dir_of(sub);
        let git_dir = fixture.git_dir_of(".");
        let inside = repository.strip_prefix(git_dir.join(MODULES)).unwrap();
        fs::write(fixture.worktree.join("left"), "left\n").unwrap();

        let kept = fixture.keep().unwrap();

        let beside = fixture.beside(1);
        let now = beside.join(ASIDE).join(inside);
        assert_eq!(
            kept,
            format!(
                "Nook kept everything of the worktree in {}, because the submodule {sub} has the \
                 commit {commit}, and Nook knows of no remote and no submodule of the repository \
                 that has it too; to push it, run git --git-dir='{}' --work-tree=. push <remote> \
                 {commit}:refs/heads/<branch>; delete that yourself once you need nothing in it",
                beside.display(),
                now.display()
            )
        );
        assert!(!fixture.worktree.exists() && !git_dir.exists() && !fixture.is_listed());
        for file in ["left", "sub/file", "sub/inner/file"] {
            assert!(beside.join(file).exists(), "{file}");
        }
        let note = fs::read_to_string(beside.join("nook-kept.txt")).unwrap();
        assert_eq!(note, format!("{kept}\n"));
        fixture.push(&kept, library, &commit);
    }
}

/// The new worktree has the same path, and its Git directory the same name.
#[test]
fn git_in_what_is_kept_does_not_change_the_worktree_of_a_retry() {
    for layout in ["modules", "embedded", "own config", "links"] {
        let fixture = Fixture::new();
        match layout {
            "embedded" => fixture.embed(),
            "own config" => {
                for sub in SUBMODULES {
                    let git = |args: &[&str]| fixture.git(sub, args);
                    let files = fixture.worktree.join(sub);
                    git(&["config", "extensions.worktreeConfig", "true"]);
                    git(&["config", "--unset", "core.worktree"]);
                    let set = ["config", "--worktree", "core.worktree"];
                    git(&[&set[..], &[files.to_str().unwrap()]].concat());
                }
            }
            "links" => {
                for sub in SUBMODULES {
                    let repository = fixture.git_dir_of(sub);
                    let pointer = fixture.worktree.join(sub).join(".git");
                    fs::remove_file(&pointer).unwrap();
                    symlink(repository, &pointer).unwrap();
                }
            }
            _ => {}
        }
        let commits = SUBMODULES.map(|sub| fixture.on_a_branch(sub));
        // Nobody could write a new `.git` in there.
        let files = fixture.worktree.join("sub/inner");
        fs::set_permissions(files, fs::Permissions::from_mode(0o555)).unwrap();
        fixture.keep().unwrap();
        fixture.restore();
        let beside = fixture.beside(1);
        for sub in SUBMODULES {
            fs::write(fixture.worktree.join(sub).join("file"), "new\n").unwrap();
            fs::write(beside.join(sub).join("file"), "old\n").unwrap();
        }

        // Without a `.git`, Git would look for a repository in the directories above.
        assert_leads_to_the_note(&beside, &beside);
        for (sub, commit) in SUBMODULES.into_iter().zip(commits) {
            let dir = beside.join(sub);
            let top = git(&dir, &["rev-parse", "--show-toplevel"]);
            let top = Path::new(&top).canonicalize().unwrap();
            assert_eq!(top, dir.canonicalize().unwrap(), "{layout}");
            assert_eq!(git(&dir, &["rev-parse", "mine"]), commit, "{layout}");
            git(&dir, &["reset", "--quiet", "--hard"]);
            let content = |dir: &Path| fs::read_to_string(dir.join("file")).unwrap();
            assert_eq!(content(&dir), "x\n", "{layout}");
            assert_eq!(content(&fixture.worktree.join(sub)), "new\n", "{layout}");
        }
    }
}

/// Such as the settings of a repository, if they are behind a link and cannot be changed here.
#[test]
fn git_names_the_note_where_it_cannot_work_in_what_is_kept() {
    let fixture = Fixture::new();
    fixture.on_a_branch("sub/inner");
    let config = fixture.git_dir_of("sub").join("config");
    let outside = fixture.path("config");
    fs::rename(&config, &outside).unwrap();
    symlink(&outside, &config).unwrap();
    // One whose repository was gone, and one that was in the Git directory of the worktree.
    let git_dir = fixture.git_dir_of(".");
    for (dir, to) in [
        ("gone", git_dir.join("modules/gone")),
        ("other", git_dir.join("other")),
        ("here", fixture.worktree.join("nowhere")),
    ] {
        fs::create_dir(fixture.worktree.join(dir)).unwrap();
        let pointer = fixture.worktree.join(dir).join(".git");
        fs::write(pointer, format!("gitdir: {}\n", to.display())).unwrap();
    }
    fs::write(fixture.worktree.join("sub/no"), "").unwrap();
    let before = fs::read_to_string(&outside).unwrap();

    fixture.keep().unwrap();

    assert_eq!(fs::read_to_string(&outside).unwrap(), before);
    let beside = fixture.beside(1);
    for dir in ["sub", "gone", "other", "here"] {
        assert_leads_to_the_note(&beside.join(dir), &beside);
    }
}

/// Nothing there is of the worktree, so nothing there goes or changes.
#[test]
fn what_is_behind_a_link_stays_as_it_is() {
    let fixture = Fixture::new();
    let outside = fixture.path("outside");
    fs::create_dir_all(outside.join("theirs")).unwrap();
    let pointer = outside.join("theirs/.git");
    let old = fixture.git_dir_of("sub");
    fs::write(&pointer, format!("gitdir: {}\n", old.display())).unwrap();
    let before = fs::read_to_string(&pointer).unwrap();
    symlink(&outside, fixture.worktree.join("link")).unwrap();
    // The objects of one are behind a link, too.
    let objects = fixture.git_dir_of("sub/inner").join("objects");
    let shared = fixture.path("shared");
    fs::rename(&objects, &shared).unwrap();
    symlink(&shared, &objects).unwrap();
    let alternates = shared.join("info/alternates");
    fs::create_dir_all(shared.join("info")).unwrap();
    fs::write(&alternates, "../more\n").unwrap();
    // Of the other one, only the directory with the list is.
    let info = fixture.git_dir_of("sub").join("objects/info");
    let theirs = fixture.path("info");
    fs::create_dir_all(&info).unwrap();
    fs::rename(&info, &theirs).unwrap();
    symlink(&theirs, &info).unwrap();
    fs::write(theirs.join("alternates"), "../more\n").unwrap();
    fixture.on_a_branch("sub");
    fixture.keep().unwrap();
    let list = fs::read_to_string(theirs.join("alternates")).unwrap();
    assert_eq!(list, "../more\n");
    assert!(fixture.beside(1).join("link").is_symlink());
    assert_eq!(fs::read_to_string(&pointer).unwrap(), before);
    assert_eq!(fs::read_to_string(&alternates).unwrap(), "../more\n");

    // The teardown can have put a link in the place of the worktree, and an agent one in that of
    // the repositories.
    fixture.restore();
    fixture.on_a_branch("sub");
    let modules = fixture.git_dir_of(".").join(MODULES);
    let theirs = fixture.path("modules");
    fs::rename(&modules, &theirs).unwrap();
    symlink(&theirs, &modules).unwrap();
    let config = fs::read_to_string(theirs.join("sub/config")).unwrap();
    assert!(config.contains("worktree = "), "{config}");
    let git = TaskGit::open(&fixture.worktree, fixture.path("index")).unwrap();
    let doubts = look(&git, &["sub".into()], &[], None);
    fs::remove_dir_all(&fixture.worktree).unwrap();
    symlink(&outside, &fixture.worktree).unwrap();
    let dirs = (git.git_dir(), git.common_dir());
    keep(fixture.repo.path(), &fixture.worktree, dirs, doubts).unwrap();
    assert!(fixture.beside(2).is_symlink());
    assert_eq!(fs::read_to_string(&pointer).unwrap(), before);
    assert!(!outside.join(".git").exists());
    assert_eq!(
        fs::read_to_string(theirs.join("sub/config")).unwrap(),
        config
    );
}

/// A repository can take objects from another one, whose place can be relative to its own.
#[test]
fn a_repository_finds_the_objects_of_another_one_from_where_it_is_kept() {
    let fixture = Fixture::new();
    let [outer, inner] = SUBMODULES.map(|sub| fixture.git_dir_of(sub));
    let lenders = ["lender", "worktree/lender"].map(|name| fixture.path(name));
    let mut commits = Vec::new();
    for (sub, lender) in SUBMODULES.into_iter().zip(&lenders) {
        let from = fixture.git_dir_of(sub);
        let clone = ["clone", "--quiet", "--bare", from.to_str().unwrap()];
        git(
            fixture.repo.path(),
            &[&clone[..], &[lender.to_str().unwrap()]].concat(),
        );
        let tree = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "lent"];
        commits.push(git(lender, &tree));
    }
    // `sub` borrows from outside of the worktree, and `inner` from in there.
    let depth = outer.join("objects").components().count() - 1;
    let relative = lenders[0].canonicalize().unwrap();
    let relative = relative.strip_prefix("/").unwrap().join("objects");
    let relative = format!("{}{}", "../".repeat(depth), relative.display());
    let absolute = lenders[1].canonicalize().unwrap().join("objects");
    let absolute = absolute.display().to_string();
    for (repository, lines) in [
        (&outer, format!("# a comment\n\n{relative}\n")),
        (&inner, format!("{absolute}\n")),
    ] {
        fs::create_dir_all(repository.join("objects/info")).unwrap();
        fs::write(repository.join("objects/info/alternates"), lines).unwrap();
    }
    for (sub, commit) in SUBMODULES.into_iter().zip(&commits) {
        fixture.git(sub, &["update-ref", "refs/heads/mine", commit]);
    }

    let kept = fixture.keep().unwrap();

    fixture.restore();
    let beside = fixture.beside(1);
    for (sub, commit) in SUBMODULES.into_iter().zip(&commits) {
        assert_eq!(&git(&beside.join(sub), &["rev-list", "-1", "mine"]), commit);
    }
    let lines = beside.join(ASIDE).join("sub/objects/info/alternates");
    let lines = fs::read_to_string(lines).unwrap();
    assert!(lines.starts_with("# a comment\n\n/"), "{lines}");
    let says = format!(
        " the submodule sub/inner needs the objects in {}, which Nook kept, too; ",
        beside.join("lender/objects").display()
    );
    assert!(kept.contains(&says), "{kept}\n{says}");
}

/// Nobody can tell here where a path in quotes leads, so it stays as Git has written it.
#[test]
fn a_path_in_quotes_that_leads_to_objects_stays() {
    let fixture = Fixture::new();
    let info = fixture.git_dir_of("sub").join("objects/info");
    fs::create_dir_all(&info).unwrap();
    fs::write(info.join("alternates"), "\"/a\\tb\"\n").unwrap();
    let kept = fixture.keep().unwrap();
    assert!(kept.contains("has a path in quotes"), "{kept}");
    let file = fixture.beside(1).join(ASIDE);
    let file = file.join("sub/objects/info/alternates");
    assert_eq!(fs::read_to_string(file).unwrap(), "\"/a\\tb\"\n");
}

/// The temporary files of a task go right after its worktree.
#[test]
fn the_text_says_what_will_be_missing_if_nook_does_not_keep_it() {
    let fixture = Fixture::new();
    let lender = fixture.git_dir_of(".").join("lender");
    git(
        fixture.repo.path(),
        &["init", "--quiet", "--bare", lender.to_str().unwrap()],
    );
    let objects = lender.join("objects").canonicalize().unwrap();
    let info = fixture.git_dir_of("sub").join("objects/info");
    fs::create_dir_all(&info).unwrap();
    fs::write(info.join("alternates"), format!("{}\n", objects.display())).unwrap();

    let kept = fixture.keep().unwrap();

    let says = format!(
        "because the submodule sub needs the objects in {}, which Nook does not keep, so once \
         that is gone, what only it has is missing; ",
        objects.display()
    );
    assert!(kept.contains(&says), "{kept}\n{says}");
}

#[test]
fn each_submodule_is_named_with_a_command_of_its_own() {
    let fixture = Fixture::new();
    let [outer, inner] = SUBMODULES.map(|sub| fixture.on_a_branch(sub));
    let kept = fixture.keep().unwrap();
    fixture.push(&kept, "outer", &outer);
    fixture.push(&kept, "inner", &inner);

    // Nobody can tell what one of them has.
    let fixture = Fixture::new();
    fs::remove_file(fixture.git_dir_of("sub").join("logs/HEAD")).unwrap();
    let inner = fixture.on_a_branch("sub/inner");
    let kept = fixture.keep().unwrap();
    let says = "nobody can tell whether everything in the submodule sub is somewhere else too: ";
    assert!(kept.contains(says), "{kept}");
    let says = format!("; the submodule sub/inner has the commit {inner}, ");
    assert!(kept.contains(&says), "{kept}");
}

#[test]
fn a_repository_that_a_submodule_has_in_itself_goes_with_the_files() {
    let fixture = Fixture::new();
    fixture.embed();
    let commit = fixture.on_a_branch("sub");

    let kept = fixture.keep().unwrap();

    let now = fixture.beside(1).join("sub/.git");
    let says = format!("--git-dir='{}' ", now.display());
    assert!(kept.contains(&says), "{kept}");
    fixture.push(&kept, "outer", &commit);
}

/// The teardown can delete the files, or the whole directory.
#[test]
fn a_repository_whose_files_are_gone_is_named_where_it_is_now() {
    for is_all_gone in [false, true] {
        let fixture = Fixture::new();
        let commit = fixture.on_a_branch("sub");
        fs::remove_dir_all(fixture.worktree.join("sub")).unwrap();
        fs::create_dir(fixture.worktree.join("sub")).unwrap();
        let git = TaskGit::open(&fixture.worktree, fixture.path("index")).unwrap();
        let doubts = look(&git, &[], &[], None);
        if is_all_gone {
            fs::remove_dir_all(&fixture.worktree).unwrap();
        }

        let dirs = (git.git_dir(), git.common_dir());
        let kept = keep(fixture.repo.path(), &fixture.worktree, dirs, doubts).unwrap();

        let (place, now) = if is_all_gone {
            (fixture.in_repository(1), fixture.in_repository(1))
        } else {
            (fixture.beside(1), fixture.beside(1).join(ASIDE))
        };
        let says = format!(
            "{KEPT}{}, because the repository {} of a submodule has the commit {commit}, ",
            place.display(),
            now.join("sub").display()
        );
        assert!(kept.starts_with(&says), "{kept}\n{says}");
        assert_eq!(fixture.beside(1).exists(), !is_all_gone);
        assert!(place.join(NOTE).exists());
        fixture.push(&kept, "outer", &commit);
    }
}

/// Git has its repository in that of the submodule of the repository, so it stays there. It
/// forgets what is checked out once nothing is at the place that it knows.
#[test]
fn a_submodule_that_is_a_worktree_itself_is_named_where_its_repository_stays() {
    let fixture = Fixture::new();
    fixture.fill_in(fixture.repo.path());
    let own = fixture.repo.path().join("sub");
    let sub = fixture.worktree.join("sub");
    fs::remove_dir_all(&sub).unwrap();
    let add = ["worktree", "add", "--quiet", "--detach"];
    git(&own, &[&add[..], &[sub.to_str().unwrap()]].concat());
    let tree = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "mine"];
    let commit = git(&sub, &tree);
    git(&sub, &["checkout", "--quiet", "--detach", &commit]);
    let repository = fixture.git_dir_of("sub").canonicalize().unwrap();
    // A copy of the file is no other place of it.
    let copy = fixture.worktree.join("copy");
    fs::create_dir(&copy).unwrap();
    fs::copy(sub.join(".git"), copy.join(".git")).unwrap();

    let kept = fixture.keep().unwrap();

    let says = format!("--git-dir='{}' ", repository.display());
    assert!(kept.contains(&says), "{kept}");
    git(&own, &["worktree", "prune", "--expire=now"]);
    let now = fixture.beside(1).join("sub");
    assert_eq!(git(&now, &["rev-parse", "HEAD"]), commit);
    let list = git(&own, &["worktree", "list", "--porcelain"]);
    let place = now.canonicalize().unwrap();
    let line = format!("worktree {}\n", place.display());
    assert!(list.contains(&line), "{list}");
    fixture.push(&kept, "outer", &commit);
}

/// The repository of the submodule moves then, and has to know where its worktree is.
#[test]
fn a_worktree_of_a_submodule_that_is_in_the_worktree_works_where_it_is_kept() {
    let fixture = Fixture::new();
    let linked = fixture.worktree.join("linked");
    let add = ["worktree", "add", "--quiet", "--detach"];
    fixture.git("sub", &[&add[..], &[linked.to_str().unwrap()]].concat());
    let tree = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "mine"];
    let commit = git(&linked, &tree);
    git(&linked, &["checkout", "--quiet", "--detach", &commit]);

    let kept = fixture.keep().unwrap();

    assert!(kept.contains("it has worktrees of its own"), "{kept}");
    let beside = fixture.beside(1);
    let prune = ["worktree", "prune", "--expire=now"];
    git(&beside.join("sub"), &prune);
    let linked = beside.join("linked");
    assert_eq!(git(&linked, &["rev-parse", "HEAD"]), commit);
}

#[test]
fn no_command_is_named_if_nobody_can_tell_what_would_be_lost() {
    let fixture = Fixture::new();
    fs::remove_file(fixture.git_dir_of("sub").join("logs/HEAD")).unwrap();

    let kept = fixture.keep().unwrap();

    let why = "because nobody can tell whether everything in the submodule sub is somewhere else \
               too: it has no reflog, so nothing names a commit that is no longer checked out; \
               delete that yourself once you need nothing in it";
    assert!(kept.ends_with(why), "{kept}");
    let kept = fixture.beside(1).join(ASIDE).join("sub/HEAD");
    assert!(kept.exists());
}

/// Such as after a retry.
#[test]
fn what_was_kept_earlier_stays_and_is_named_whenever_a_task_is_closed() {
    let fixture = Fixture::new();
    assert_eq!(fixture.there(), None);
    let problems = |left: Option<&str>| {
        let left = left.map(str::to_owned);
        let problems = Problems {
            teardown_failure: None,
            left,
        };
        let problems = problems.with_kept(fixture.repo.path(), &fixture.worktree);
        problems.left
    };
    assert_eq!(problems(None), None);
    assert_eq!(problems(Some("other")).as_deref(), Some("other"));

    let first = fixture.on_a_branch("sub");
    fixture.keep().unwrap();
    fixture.restore();
    let second = fixture.on_a_branch("sub/inner");
    let kept = fixture.keep().unwrap();

    let [one, two, three] = [1, 2, 3].map(|number| fixture.beside(number));
    assert!(
        kept.starts_with(&format!("{KEPT}{}, ", two.display())),
        "{kept}"
    );
    let has = |place: &Path, sub: &str, commit: &str| {
        assert_eq!(git(&place.join(sub), &["rev-parse", "mine"]), commit);
    };
    has(&one, "sub", &first);
    has(&two, "sub/inner", &second);

    let both = format!("{KEPT}{} and {}{SEE}", one.display(), two.display());
    assert_eq!(fixture.there(), Some(both.clone()));
    assert_eq!(problems(None), Some(both.clone()));
    let left = format!("{LEFT}/w/file");
    assert_eq!(problems(Some(&left)), Some(format!("{left}; {both}")));
    // This says more.
    assert_eq!(problems(Some(&kept)), Some(kept));

    // A person deletes the first one, and puts something else there.
    fs::remove_dir_all(&one).unwrap();
    fs::create_dir(one.with_file_name("9-mine")).unwrap();
    let last = format!("{KEPT}{}{SEE}", two.display());
    assert_eq!(fixture.there(), Some(last));
    fixture.restore();
    let third = fixture.on_a_branch("sub");
    fixture.keep().unwrap();
    has(&two, "sub/inner", &second);
    has(&three, "sub", &third);
}

/// As on another disk. The file is where the repositories would go.
#[test]
fn repositories_that_cannot_be_with_the_files_are_kept_in_the_repository() {
    let fixture = Fixture::new();
    let commit = fixture.on_a_branch("sub");
    fs::write(fixture.worktree.join(ASIDE), "a file\n").unwrap();

    let kept = fixture.keep().unwrap();

    let (beside, in_repository) = (fixture.beside(1), fixture.in_repository(1));
    let both = format!("{} and {}", beside.display(), in_repository.display());
    assert!(
        kept.starts_with(&format!("{KEPT}{both}, because ")),
        "{kept}"
    );
    assert!(fixture.there().unwrap().contains(&both));
    let file = fs::read_to_string(beside.join(ASIDE)).unwrap();
    assert_eq!(file, "a file\n");
    assert_eq!(git(&beside.join("sub"), &["rev-parse", "mine"]), commit);
    fixture.push(&kept, "outer", &commit);

    // Only the repositories of the first one are left.
    fs::remove_dir_all(&beside).unwrap();
    fixture.restore();
    fixture.on_a_branch("sub");
    fixture.keep().unwrap();
    assert!(!beside.exists() && fixture.beside(2).exists());
}

/// An agent can have put it there.
#[test]
fn a_file_with_the_name_of_the_note_stays_as_it_is() {
    let fixture = Fixture::new();
    fixture.on_a_branch("sub");
    let note = fixture.worktree.join(NOTE);
    fs::write(&note, "mine\n").unwrap();
    fixture.keep().unwrap();
    let left = fs::read_to_string(fixture.beside(1).join(NOTE)).unwrap();
    assert_eq!(left, "mine\n");

    fixture.restore();
    fixture.on_a_branch("sub");
    let outside = fixture.path("outside");
    symlink(&outside, &note).unwrap();
    fixture.keep().unwrap();
    assert!(!outside.exists());
}

/// Nook is killed after it has moved the directory of the worktree, or also the repositories.
/// Nothing in the Git directory says then that something could be lost.
#[test]
fn what_was_cut_short_is_finished() {
    for are_moved in [false, true] {
        let fixture = Fixture::new();
        let commit = fixture.on_a_branch("sub");
        let modules = fixture.git_dir_of(".").join(MODULES);
        let error = fixture.keep_until_it_is_moved();
        let place = fixture.beside(1);
        let says = format!(
            "the submodule sub has the commit {commit}, and Nook knows of no remote and no \
             submodule of the repository that has it too, so the worktree {} goes to {}, but {} \
             could not be moved after it",
            fixture.worktree.display(),
            place.display(),
            modules.canonicalize().unwrap().display()
        );
        assert!(error.contains(&says), "{error}\n{says}");
        assert!(!place.join(NOTE).exists());
        if are_moved {
            fs::rename(&modules, place.join(ASIDE)).unwrap();
        }

        let kept = fixture.go_on().unwrap().unwrap();

        assert!(
            kept.starts_with(&format!("{KEPT}{}, ", place.display())),
            "{kept}"
        );
        assert!(!fixture.is_listed());
        fixture.push(&kept, "outer", &commit);
        let note = fs::read_to_string(place.join(NOTE)).unwrap();
        assert_eq!(note, format!("{kept}\n"));
        assert_eq!(git(&place.join("sub"), &["rev-parse", "mine"]), commit);
        assert_leads_to_the_note(&place, &place);

        // Later, a person deletes the directory of the worktree. What was kept has nothing to do
        // with that.
        fixture.restore();
        let later = fixture.on_a_branch("sub/inner");
        let repository = fixture.git_dir_of("sub/inner");
        fs::remove_dir_all(&fixture.worktree).unwrap();
        let error = fixture.go_on().unwrap_err();
        assert!(error.contains(&later), "{error}");
        assert!(repository.exists() && fixture.is_listed());
    }
}

/// Then the Git directory of the worktree never had one.
#[test]
fn what_was_cut_short_is_finished_if_the_repository_was_in_the_submodule() {
    let fixture = Fixture::new();
    fixture.embed();
    let commit = fixture.on_a_branch("sub");
    let pointers = [".git", "sub/inner/.git"];
    let before = pointers.map(|path| fs::read(fixture.worktree.join(path)).unwrap());
    // Git does not forget a worktree that is locked.
    let worktree = fixture.worktree.to_str().unwrap();
    fixture.repo.git(&["worktree", "lock", worktree]);
    fixture.keep().unwrap_err();
    fixture.repo.git(&["worktree", "unlock", worktree]);
    let place = fixture.beside(1);
    // As if Nook had been killed right after the directory was moved.
    fs::remove_file(place.join(NOTE)).unwrap();
    for (path, before) in pointers.into_iter().zip(before) {
        fs::write(place.join(path), before).unwrap();
    }

    let kept = fixture.go_on().unwrap().unwrap();

    fixture.push(&kept, "outer", &commit);
    assert!(place.join(NOTE).exists() && !fixture.is_listed());
    assert_leads_to_the_note(&place, &place);
    let inner = git(&place.join("sub/inner"), &["rev-parse", "--git-dir"]);
    let modules = place.join("sub/.git/modules/inner");
    assert_eq!(
        Path::new(&inner).canonicalize().unwrap(),
        modules.canonicalize().unwrap()
    );
}

/// Only the directory that Nook moved itself is finished.
#[test]
fn a_directory_that_a_person_made_is_not_taken_for_an_unfinished_one() {
    // Nook never began.
    let fixture = Fixture::new();
    let commit = fixture.on_a_branch("sub");
    fs::create_dir_all(fixture.beside(1)).unwrap();
    fs::write(fixture.beside(1).join("theirs"), "x\n").unwrap();
    fs::remove_dir_all(&fixture.worktree).unwrap();
    let error = fixture.go_on().unwrap_err();
    assert!(error.contains(&commit), "{error}");
    let files = fs::read_dir(fixture.beside(1)).unwrap();
    assert_eq!(files.count(), 1);

    // A person took away what Nook had moved, and put something else there.
    let fixture = Fixture::new();
    let commit = fixture.on_a_branch("sub");
    fixture.keep_until_it_is_moved();
    let aside = fixture.path("aside");
    fs::rename(fixture.beside(1), &aside).unwrap();
    fs::create_dir(fixture.beside(1)).unwrap();
    let error = fixture.go_on().unwrap_err();
    assert!(error.contains(&commit), "{error}");
    assert_eq!(fs::read_dir(fixture.beside(1)).unwrap().count(), 0);
    fs::remove_dir(fixture.beside(1)).unwrap();
    fs::rename(&aside, fixture.beside(1)).unwrap();
    let kept = fixture.go_on().unwrap().unwrap();
    fixture.push(&kept, "outer", &commit);
}

/// Somebody can lock it while the teardown runs.
#[test]
fn nothing_is_lost_if_git_does_not_forget_the_worktree() {
    let fixture = Fixture::new();
    let commit = fixture.on_a_branch("sub");
    let worktree = fixture.worktree.to_str().unwrap();
    fixture.repo.git(&["worktree", "lock", worktree]);

    let error = fixture.keep().unwrap_err();

    assert!(error.contains("locked"), "{error}");
    let kept = format!("{KEPT}{}, ", fixture.beside(1).display());
    assert!(error.contains(&format!("; {kept}")), "{error}");
    assert!(fixture.is_listed());
    fixture.repo.git(&["worktree", "unlock", worktree]);
    let again = fixture.go_on().unwrap().unwrap();
    assert!(again.starts_with(&kept), "{again}");
    assert!(error.ends_with(&again), "{error}\n{again}");
    assert!(!fixture.is_listed());
    fixture.push(&again, "outer", &commit);
}

/// The name of a branch can be nearly as long as a file system allows for one directory.
#[test]
fn a_worktree_with_a_long_name_is_kept() {
    let mut fixture = Fixture::new();
    fixture.worktree = fixture.path(&"w".repeat(255));
    let long = fixture.worktree.to_str().unwrap();
    let add = ["worktree", "add", "--quiet", "--detach", long];
    fixture.repo.git(&add);
    fixture.fill_in(&fixture.worktree);
    let commit = fixture.on_a_branch("sub");

    let kept = fixture.keep().unwrap();

    assert!(!fixture.worktree.exists() && fixture.beside(1).join("sub/file").exists());
    fixture.push(&kept, "outer", &commit);
}

/// Such as in a directory that nobody can write. Here a file is in the way.
#[test]
fn nothing_changes_if_nothing_can_be_moved() {
    let fixture = Fixture::new();
    let commit = fixture.on_a_branch("sub");
    let repository = fixture.git_dir_of("sub");
    let pointer = fs::read(fixture.worktree.join("sub/.git")).unwrap();
    let blocks = [
        fixture.path(".nook-kept"),
        fixture.common_dir().join(IN_COMMON),
    ];
    for file in &blocks {
        fs::write(file, "").unwrap();
    }

    let error = fixture.keep().unwrap_err();

    let start = format!(
        "the worktree {} was not removed, because the submodule sub has the commit {commit}, ",
        fixture.worktree.display()
    );
    assert!(error.starts_with(&start), "{error}");
    let end = "; the teardown has run already, and runs again the next time; if you drop the task \
               then, what the teardown changed is committed to the branch with everything else, so \
               look at git status in the worktree first";
    assert!(error.ends_with(end), "{error}");
    let says = format!(
        ", and it could not be moved to {}: ",
        fixture.beside(1).display()
    );
    assert!(error.contains(&says), "{error}");
    assert!(fixture.worktree.join("sub/file").exists());
    assert_eq!(fixture.git_dir_of("sub"), repository);
    let now = fs::read(fixture.worktree.join("sub/.git")).unwrap();
    assert_eq!(now, pointer);
    assert!(!fixture.git_dir_of(".").join(UNFINISHED).exists());
    assert_eq!(fixture.there(), None);

    // The teardown can have deleted the directory. The repositories cannot be moved either.
    let git = TaskGit::open(&fixture.worktree, fixture.path("index")).unwrap();
    let doubts = look(&git, &["sub".into()], &[], None);
    fs::remove_dir_all(&fixture.worktree).unwrap();
    let dirs = (git.git_dir(), git.common_dir());
    let error = keep(fixture.repo.path(), &fixture.worktree, dirs, doubts).unwrap_err();
    let error = error.to_string();
    assert!(error.contains(&commit), "{error}");
    assert!(error.contains(" could not be moved after it"), "{error}");
    assert!(repository.join("HEAD").exists());

    // Now they can.
    for file in &blocks {
        fs::remove_file(file).unwrap();
    }
    let kept = fixture.go_on().unwrap().unwrap();
    assert!(fixture.in_repository(1).join(NOTE).exists());
    fixture.push(&kept, "outer", &commit);
}

/// The teardown can delete the whole directory, also with a submodule whose repository is
/// somewhere else.
#[test]
fn the_text_has_a_place_also_if_nothing_is_left_to_move() {
    let fixture = Fixture::new();
    let git = TaskGit::open(&fixture.worktree, fixture.path("index")).unwrap();
    fs::remove_file(fixture.git_dir_of("sub").join("logs/HEAD")).unwrap();
    let doubts = look(&git, &["sub".into()], &[], None);
    fs::remove_dir_all(&fixture.worktree).unwrap();
    fs::remove_dir_all(git.git_dir().join(MODULES)).unwrap();
    let dirs = (git.git_dir(), git.common_dir());

    let kept = keep(fixture.repo.path(), &fixture.worktree, dirs, doubts).unwrap();

    let beside = fixture.beside(1);
    assert!(
        kept.starts_with(&format!("{KEPT}{}, because nobody", beside.display())),
        "{kept}"
    );
    assert_leads_to_the_note(&beside, &beside);
    let note = fs::read_to_string(beside.join(NOTE)).unwrap();
    assert_eq!(note, format!("{kept}\n"));
}
