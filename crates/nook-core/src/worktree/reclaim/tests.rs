use std::os::unix::fs::{PermissionsExt, symlink};

use nook_test_support::{TempHome, TestRepo};

use super::*;

struct Fixture {
    git: TaskGit,
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    /// A repository that ignores `out/` and `cache/`, with a file in each.
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write(".gitignore", "out/\ncache/\n");
        repo.write("src/code", "x\n");
        repo.commit("initial commit");
        repo.write("out/deep/file", "x");
        repo.write("sub/cache/file", "x");
        let git = TaskGit::open(repo.path(), home.path().join("index")).unwrap();
        Self { git, home, repo }
    }

    fn path(&self, path: &str) -> PathBuf {
        self.repo.path().join(path)
    }

    fn find(&self, dir: &str) -> Option<Output<'_>> {
        Output::find(&self.git, Path::new(dir), &[]).unwrap()
    }

    fn trash(&self) -> Trash {
        Trash::new(self.home.path()).unwrap()
    }
}

#[test]
fn output_that_git_ignores_goes_and_nothing_else() {
    let fixture = Fixture::new();
    fixture.repo.write("src/new", "x");
    let mut trash = fixture.trash();
    for dir in ["out", "./sub/cache"] {
        assert!(fixture.find(dir).unwrap().move_to(&mut trash).unwrap());
    }
    assert!(!fixture.path("out").exists());
    assert!(!fixture.path("sub/cache").exists());
    assert!(fixture.path("sub").exists());
    assert!(fixture.path("src/new").exists());

    let dir = trash.dir.clone();
    assert!(dir.exists());
    trash.delete().unwrap();
    assert!(!dir.exists());
    assert!(fixture.find("out").is_none(), "it is gone");
}

#[test]
fn a_directory_that_ignores_itself_counts_as_ignored() {
    let fixture = Fixture::new();
    fixture.repo.write(".venv/.gitignore", "*\n");
    fixture.repo.write(".venv/lib", "x");
    assert!(fixture.find(".venv").is_some());
}

#[test]
fn what_git_tracks_or_does_not_ignore_stays() {
    let fixture = Fixture::new();
    assert!(fixture.find("src").is_none(), "tracked");
    assert!(fixture.find("SRC").is_none(), "tracked in another case");
    fixture.repo.write("dist/new", "x");
    assert!(fixture.find("dist").is_none(), "not ignored");
    fixture.repo.git(&["add", "--force", "out/deep/file"]);
    assert!(fixture.find("out").is_none(), "ignored and tracked");
    fixture.repo.write("file", "x");
    assert!(fixture.find("file").is_none(), "no directory");
}

#[test]
fn another_repository_and_what_is_in_it_stays() {
    let fixture = Fixture::new();
    fixture.repo.write("sub/cache/own/.git/HEAD", "x");
    fixture.repo.write("sub/cache/own/build/file", "x");
    assert!(fixture.find("sub/cache/own").is_none());
    assert!(fixture.find("sub/cache/own/build").is_none());
    assert!(fixture.find("sub/cache/own/.git").is_none());
}

#[test]
fn output_with_a_repository_anywhere_below_stays() {
    let fixture = Fixture::new();
    fixture.repo.write("out/deep/.github/file", "x");
    fixture.repo.write("out/deep/x.git/file", "x");
    assert!(fixture.find("out").is_some(), "it has no repository");
    // The second one is the file that a worktree or a submodule has.
    for repository in ["out/deep/tool/.git/HEAD", "sub/cache/tool/.git"] {
        fixture.repo.write(repository, "x");
    }
    assert!(fixture.find("out").is_none(), "a directory");
    assert!(fixture.find("sub/cache").is_none(), "a file");
}

#[test]
fn output_that_cannot_be_searched_stays() {
    let fixture = Fixture::new();
    let deep = fixture.path("out/deep");
    let set = |mode| fs::set_permissions(&deep, fs::Permissions::from_mode(mode)).unwrap();
    set(0o000);
    if fs::read_dir(&deep).is_ok() {
        // Root can read everything.
        return;
    }
    let found = fixture.find("out").is_some();
    set(0o700);
    assert!(!found);
    assert!(fixture.find("out").is_some());
}

#[test]
fn read_only_output_goes_too() {
    let fixture = Fixture::new();
    for dir in ["out/deep", "out"] {
        let read_only = fs::Permissions::from_mode(0o500);
        fs::set_permissions(fixture.path(dir), read_only).unwrap();
    }
    let mut trash = fixture.trash();
    assert!(fixture.find("out").unwrap().move_to(&mut trash).unwrap());
    assert!(!fixture.path("out").exists());

    let dir = trash.dir.clone();
    trash.delete().unwrap();
    assert!(!dir.exists());
}

/// The first removal does not hold the lock any more while it deletes.
#[test]
fn a_removal_that_still_deletes_leaves_what_the_next_one_moved_out() {
    let fixture = Fixture::new();
    let mut first = fixture.trash();
    fixture.find("out").unwrap().move_to(&mut first).unwrap();
    let mut second = fixture.trash();
    { fixture.find("sub/cache").unwrap().move_to(&mut second) }.unwrap();

    first.delete().unwrap();

    assert!(second.dir.join("0/file").exists());
    second.delete().unwrap();
    assert!(!Trash::is_left(fixture.home.path()));
}

#[test]
fn what_nook_put_there_stays() {
    let fixture = Fixture::new();
    let find = |kept: &str| Output::find(&fixture.git, Path::new("./out"), &[kept.into()]).unwrap();
    assert!(find("out/deep/file").is_none());
    assert!(find("out").is_none());
    assert!(find("output").is_some());
}

#[test]
fn a_link_is_not_followed_out_of_the_worktree() {
    let fixture = Fixture::new();
    let mine = fixture.home.path().join("mine");
    fs::create_dir_all(mine.join("cache")).unwrap();
    fs::write(mine.join("cache/file"), "x").unwrap();
    fs::remove_dir_all(fixture.path("out")).unwrap();
    symlink(&mine, fixture.path("out")).unwrap();
    assert!(fixture.find("out").is_none());
    assert!(fixture.find("out/cache").is_none());

    // The agent puts the link there after Nook has looked.
    let found = fixture.find("sub/cache").unwrap();
    fs::rename(fixture.path("sub"), fixture.path("moved")).unwrap();
    symlink(&mine, fixture.path("sub")).unwrap();
    let mut trash = fixture.trash();
    found.move_to(&mut trash).unwrap();
    trash.delete().unwrap();

    assert!(mine.join("cache/file").exists());
}

#[test]
fn what_became_tracked_after_nook_has_looked_goes_back() {
    let fixture = Fixture::new();
    let found = fixture.find("out").unwrap();
    fixture.repo.git(&["add", "--force", "out/deep/file"]);
    let mut trash = fixture.trash();

    assert!(!found.move_to(&mut trash).unwrap());
    trash.delete().unwrap();

    assert!(fixture.path("out/deep/file").exists());
}

/// The agent can write the settings of a submodule.
#[test]
fn output_goes_without_running_a_program_that_a_submodule_names() {
    let fixture = Fixture::new();
    let library = TestRepo::init(fixture.home.path().join("library"));
    library.write("file", "x\n");
    library.commit("a library");
    let library = library.path().to_str().unwrap();
    let allow = ["-c", "protocol.file.allow=always"];
    let add = ["submodule", "--quiet", "add", library, "library"];
    fixture.repo.git(&[&allow[..], &add].concat());
    fixture.repo.commit("add a library");
    let ran = fixture.home.path().join("ran");
    let program = format!("touch '{}'; cat", ran.display());
    let set = ["-C", "library", "config", "filter.agent.clean", &program];
    fixture.repo.git(&set);
    let info = fixture.path(".git/modules/library/info");
    fs::create_dir_all(&info).unwrap();
    fs::write(info.join("attributes"), "* filter=agent\n").unwrap();
    fixture.repo.write("library/file", "y\n");

    let mut trash = fixture.trash();
    assert!(fixture.find("out").unwrap().move_to(&mut trash).unwrap());

    assert!(!ran.exists());
    fixture.repo.git(&["status"]);
    assert!(ran.exists(), "git alone runs it");
}

#[test]
fn what_an_earlier_removal_left_is_deleted_by_the_next_one() {
    let fixture = Fixture::new();
    let mut trash = fixture.trash();
    fixture.find("out").unwrap().move_to(&mut trash).unwrap();
    let moved = trash.dir.join("0/deep/file");
    assert!(moved.exists());
    // As if Nook was killed before it deleted that.
    drop(trash);

    let trash = fixture.trash();

    assert!(!moved.exists());
    trash.delete().unwrap();
}
