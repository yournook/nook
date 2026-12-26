use std::os::unix::fs::symlink;

use nook_test_support::git;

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
        self.path(&format!("{}~kept-{number}", self.name()))
    }

    /// Where its repositories are if they cannot be with it.
    fn in_repository(&self, number: usize) -> PathBuf {
        let name = format!(".git/{}~kept-{number}", self.name());
        self.repo.path().canonicalize().unwrap().join(name)
    }

    fn name(&self) -> &str {
        self.worktree.file_name().unwrap().to_str().unwrap()
    }

    /// Keeps the worktree because of what is found in it.
    fn keep(&self) -> Result<String, String> {
        let git = TaskGit::open(&self.worktree, self.path("index")).unwrap();
        let doubts = look(&git, &git.submodules().unwrap(), &[], None);
        let dirs = (git.git_dir(), git.common_dir());
        let kept = keep(self.repo.path(), &self.worktree, dirs, &doubts);
        kept.map_err(|error| describe(&error))
    }

    /// As when a person cleans the task again.
    fn go_on(&self) -> Result<Option<String>, String> {
        let gone = remove_gone(self.repo.path(), &self.worktree, &[], None);
        gone.map_err(|error| error.to_string())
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
        // It would lead to the next worktree.
        assert!(!beside.join(".git").exists());
        let note = fs::read_to_string(beside.join("nook-kept.txt")).unwrap();
        assert_eq!(note, format!("{kept}\n"));
        fixture.push(&kept, library, &commit);
    }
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
    let sub = fixture.worktree.join("sub");
    let modules = fixture.git_dir_of(".").join(MODULES);
    fs::remove_file(sub.join(".git")).unwrap();
    fs::rename(modules.join("sub"), sub.join(".git")).unwrap();
    // As when somebody cloned it by hand.
    let unset = ["config", "--file", "sub/.git/config"];
    fixture.git(".", &[&unset[..], &["--unset", "core.worktree"]].concat());
    fs::remove_dir_all(sub.join("inner")).unwrap();
    fs::create_dir(sub.join("inner")).unwrap();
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
        let kept = keep(fixture.repo.path(), &fixture.worktree, dirs, &doubts).unwrap();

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

/// Git has its repository in that of the submodule of the repository, so it stays there.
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

    let kept = fixture.keep().unwrap();

    let says = format!("--git-dir='{}' ", repository.display());
    assert!(kept.contains(&says), "{kept}");
    fixture.push(&kept, "outer", &commit);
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
        let repository = place.join(ASIDE).join(sub);
        let repository = repository.to_str().unwrap();
        let read = ["--git-dir", repository, "--work-tree", "."];
        let mine = git(
            fixture.repo.path(),
            &[&read[..], &["rev-parse", "mine"]].concat(),
        );
        assert_eq!(mine, commit);
    };
    has(&one, "sub", &first);
    has(&two, "sub/modules/inner", &second);

    let both = format!("{KEPT}{} and {}{SEE}", one.display(), two.display());
    assert_eq!(fixture.there(), Some(both.clone()));
    assert_eq!(problems(None), Some(both.clone()));
    let left = format!("{LEFT}/w/file");
    assert_eq!(problems(Some(&left)), Some(format!("{left}; {both}")));
    // This says more.
    assert_eq!(problems(Some(&kept)), Some(kept));

    // A person deletes the first one, and something else has a name that is similar.
    fs::remove_dir_all(&one).unwrap();
    fs::create_dir(fixture.path("worktree~kept-9-mine")).unwrap();
    let last = format!("{KEPT}{}{SEE}", two.display());
    assert_eq!(fixture.there(), Some(last));
    fixture.restore();
    let third = fixture.on_a_branch("sub");
    fixture.keep().unwrap();
    has(&two, "sub/modules/inner", &second);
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
    fixture.push(&kept, "outer", &commit);

    // What a person deletes later is theirs, and this is not half of what was kept.
    fs::remove_file(beside.join(ASIDE)).unwrap();
    fixture.restore();
    let later = fixture.on_a_branch("sub/inner");
    fs::remove_dir_all(&fixture.worktree).unwrap();
    let error = fixture.go_on().unwrap_err();
    assert!(error.contains(&later), "{error}");
    assert!(!beside.join(ASIDE).exists());

    // Only the repositories of the first one are left.
    fs::remove_dir_all(&beside).unwrap();
    fixture.repo.git(&["worktree", "prune"]);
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

/// Nook is killed after it has moved the directory of the worktree.
#[test]
fn what_was_cut_short_goes_on() {
    let fixture = Fixture::new();
    let commit = fixture.on_a_branch("sub");
    fs::rename(&fixture.worktree, fixture.beside(1)).unwrap();
    assert!(fixture.is_listed());

    let kept = fixture.go_on().unwrap().unwrap();

    let place = fixture.beside(1);
    assert!(
        kept.starts_with(&format!("{KEPT}{}, ", place.display())),
        "{kept}"
    );
    assert!(!fixture.is_listed());
    fixture.push(&kept, "outer", &commit);
    assert!(fixture.there().unwrap().contains(place.to_str().unwrap()));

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

/// Somebody can lock it while the teardown runs.
#[test]
fn nothing_is_lost_if_git_does_not_forget_the_worktree() {
    let fixture = Fixture::new();
    let commit = fixture.on_a_branch("sub");
    let worktree = fixture.worktree.to_str().unwrap();
    fixture.repo.git(&["worktree", "lock", worktree]);

    let error = fixture.keep().unwrap_err();

    assert!(error.contains("locked"), "{error}");
    let kept = format!("; {KEPT}{}, ", fixture.beside(1).display());
    assert!(error.contains(&kept), "{error}");
    assert!(fixture.is_listed());
    fixture.repo.git(&["worktree", "unlock", worktree]);
    assert_eq!(fixture.go_on().unwrap(), None);
    assert!(!fixture.is_listed());
    let there = fixture.there().unwrap();
    assert!(there.contains(fixture.beside(1).to_str().unwrap()));
    fixture.push(&error, "outer", &commit);
}

/// The names of the directories would be longer than a file system allows.
#[test]
fn nothing_changes_if_nothing_can_be_moved() {
    let mut fixture = Fixture::new();
    let long = fixture.path(&"w".repeat(250));
    let names = [&fixture.worktree, &long].map(|path| path.to_str().unwrap().to_owned());
    let add = ["worktree", "add", "--quiet", "--detach", &names[1]];
    fixture.repo.git(&add);
    fixture.worktree = long;
    fixture.fill_in(&fixture.worktree);
    let commit = fixture.on_a_branch("sub");
    let repository = fixture.git_dir_of("sub");

    let error = fixture.keep().unwrap_err();

    let start = format!(
        "the worktree {} was not removed, because the submodule sub has the commit {commit}, ",
        names[1]
    );
    assert!(error.starts_with(&start), "{error}");
    let end = "; the teardown has run already, and runs again the next time";
    assert!(error.ends_with(end), "{error}");
    let says = format!(
        ", and it could not be moved to {}: ",
        fixture.beside(1).display()
    );
    assert!(error.contains(&says), "{error}");
    assert!(fixture.worktree.join("sub/file").exists());
    assert_eq!(fixture.git_dir_of("sub"), repository);
    assert_eq!(fixture.there(), None);

    // The teardown can have deleted the directory. The repositories cannot be moved either.
    let git = TaskGit::open(&fixture.worktree, fixture.path("index")).unwrap();
    let doubts = look(&git, &["sub".into()], &[], None);
    fs::remove_dir_all(&fixture.worktree).unwrap();
    let dirs = (git.git_dir(), git.common_dir());
    let error = keep(fixture.repo.path(), &fixture.worktree, dirs, &doubts).unwrap_err();
    let error = error.to_string();
    assert!(error.contains(&commit), "{error}");
    let says = format!(
        "{} could not be moved",
        git.git_dir().join(MODULES).display()
    );
    assert!(error.contains(&says), "{error}");
    assert!(repository.join("HEAD").exists());
}
