use std::os::unix::fs::{PermissionsExt as _, symlink};

use nook_test_support::TempHome;

use super::*;
use crate::system::task_dir::take_in;

struct Fixture {
    home: TempHome,
    nook: NookDir,
    project: ProjectName,
    id: TaskId,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        Self {
            nook: NookDir::new(home.nook_dir()),
            home,
            project: "app".parse().unwrap(),
            id: TaskId::new(7).unwrap(),
        }
    }

    fn path(&self, path: &str) -> PathBuf {
        self.home.nook_dir().join("tmp/app").join(path)
    }

    fn moved(&self) -> PathBuf {
        let worktree = self.home.path().join("worktree");
        fs::create_dir_all(worktree.join("src")).unwrap();
        fs::write(worktree.join("src/code"), "x").unwrap();
        take_in(&self.nook, &self.project, self.id, &worktree).unwrap()
    }

    fn take(&self, moved: &Path) -> bool {
        take(&self.nook, &self.project, self.id, moved)
    }
}

/// A person can drop a task, retry it, and drop it again before the first worktree is gone.
#[test]
fn every_worktree_that_was_taken_goes_and_nothing_that_a_link_leads_to() {
    let fixture = Fixture::new();
    let mine = fixture.home.path().join("mine");
    fs::create_dir(&mine).unwrap();
    fs::write(mine.join("file"), "x").unwrap();
    for number in ["1", "2"] {
        let moved = fixture.moved();
        symlink(&mine, moved.join("link")).unwrap();
        let read_only = fs::Permissions::from_mode(0o500);
        fs::set_permissions(moved.join("src"), read_only).unwrap();
        assert!(fixture.take(&moved));
        assert!(!moved.exists());
        assert!(
            fixture
                .path("7.gone")
                .join(number)
                .join("src/code")
                .exists()
        );
    }

    delete_all(&fixture.nook, &fixture.project);

    assert!(!fixture.path("7.gone").exists());
    assert!(fixture.path("7").exists(), "a later run can use it");
    assert!(mine.join("file").exists());
}

#[test]
fn only_what_nook_put_there_goes() {
    let fixture = Fixture::new();
    let others = ["mine.gone/1/file", "7.kept/1/file", "7/file"];
    for file in others.map(|file| fixture.path(file)) {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "x").unwrap();
    }
    let mine = fixture.home.path().join("mine");
    fs::create_dir_all(mine.join("1")).unwrap();
    symlink(&mine, fixture.path("8.gone")).unwrap();

    delete_all(&fixture.nook, &fixture.project);

    assert!(others.iter().all(|file| fixture.path(file).exists()));
    assert!(mine.join("1").exists());
}

/// Only macOS has a file that its owner cannot delete.
#[cfg(target_os = "macos")]
#[test]
fn what_cannot_be_deleted_is_not_taken_and_what_gets_so_later_is_logged_and_tried_again() {
    use crate::system::logging::logged;

    let fixture = Fixture::new();
    let moved = fixture.moved();
    let locked = nook_test_support::Locked::new(fixture.home.path(), &moved.join("src/code"));
    assert!(!fixture.take(&moved), "whoever closes the task is told");
    assert!(moved.join("src/code").exists());
    drop(locked);

    assert!(fixture.take(&moved));
    let file = fixture.path("7.gone/1/src/code");
    let locked = nook_test_support::Locked::new(fixture.home.path(), &file);
    let delete = || logged(|| delete_all(&fixture.nook, &fixture.project)).1;
    let log = delete();
    assert!(log.contains(file.to_str().unwrap()), "{log}");
    assert!(file.exists());
    drop(locked);
    delete();
    assert!(!fixture.path("7.gone").exists());
}

/// The directories in `/etc` belong to root, and macOS locks none of them, as it does in `/usr`.
#[test]
fn a_directory_of_another_user_cannot_be_deleted() {
    let is_root = rustix::process::geteuid().is_root();
    assert!(is_root || !can_be_deleted(Path::new("/etc")).unwrap());
}
