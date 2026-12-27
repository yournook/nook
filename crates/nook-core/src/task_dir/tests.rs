use std::os::unix::fs::{PermissionsExt, symlink};

use nook_test_support::TempHome;

use super::*;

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

    fn create(&self) -> PathBuf {
        create(&self.nook, &self.project, self.id).unwrap()
    }

    /// Whether nothing is left.
    fn remove(&self) -> bool {
        let removed = remove(&self.nook, &self.project, self.id.into());
        removed.is_some_and(|removed| removed.left().is_none())
    }

    /// A directory of the user with a file in it.
    fn of_the_user(&self) -> PathBuf {
        let dir = self.home.path().join("mine");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("file"), "x").unwrap();
        dir
    }
}

#[test]
fn a_marked_directory_goes_with_everything_in_it_but_not_what_a_link_leads_to() {
    let fixture = Fixture::new();
    assert!(fixture.remove(), "there is nothing yet");
    let mine = fixture.of_the_user();
    let dir = fixture.create();
    let mode = fs::metadata(&dir).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    fs::create_dir(dir.join("cache")).unwrap();
    fs::write(dir.join("cache/file"), "x").unwrap();
    symlink(&mine, dir.join("link")).unwrap();

    assert!(fixture.remove());

    assert!(!dir.exists());
    assert!(mine.join("file").exists());
}

#[test]
fn what_does_not_have_the_mark_of_the_task_stays() {
    let fixture = Fixture::new();
    let dir = fixture.create();
    for mark in [
        r#"{"project":"app","task":8}"#,
        r#"{"project":"web","task":7}"#,
        r#"{"project":"app","task":0}"#,
        "x",
    ] {
        fs::write(dir.join(MARK), mark).unwrap();
        assert!(!fixture.remove(), "{mark}");
        assert!(dir.exists(), "{mark}");
    }
    let mark = dir.join(MARK);
    fs::remove_file(&mark).unwrap();
    assert!(!fixture.remove(), "no mark");
    // The mark of another directory does not count.
    let elsewhere = fixture.home.path().join("mark");
    fs::write(&elsewhere, r#"{"project":"app","task":7}"#).unwrap();
    symlink(&elsewhere, &mark).unwrap();
    assert!(!fixture.remove(), "a link as the mark");
    assert!(dir.exists());

    fs::write(&elsewhere, "of the user").unwrap();
    fixture.create();
    assert_eq!(fs::read_to_string(&elsewhere).unwrap(), "of the user");
    assert!(fixture.remove(), "the next run marks it again");
}

#[test]
fn what_nook_moved_out_of_the_worktree_goes_only_if_nobody_needs_it() {
    let fixture = Fixture::new();
    let whose = Whose::Task(fixture.id);
    let settle = || settle(&fixture.nook, &fixture.project, whose);
    let kept = || kept(&fixture.nook, &fixture.project, whose);
    let make = |path: &Path| fs::create_dir_all(path.join("tool")).unwrap();
    let dir = fixture.create();
    make(&dir.join(".nook-reclaimed-0/0.cleared"));
    make(&dir.join(".nook-reclaimed-0/1"));

    assert!(fixture.remove());

    assert!(!dir.exists());
    let of_the_project = dir.parent().unwrap();
    let place = of_the_project.join("7.kept/1");
    assert!(place.join("tool").exists());
    assert_eq!(kept(), [&*place]);
    assert_eq!(settle(), [&*place]);
    let of_all = || kept_of_all(&fixture.nook, &fixture.project);
    assert_eq!(of_all(), [(fixture.id, vec![place.clone()])]);

    // It cannot be moved there, so it stays where it is, with the mark.
    fs::remove_dir_all(of_the_project.join("7.kept")).unwrap();
    fs::write(of_the_project.join("7.kept"), "x").unwrap();
    fixture.create();
    let stuck = dir.join(".nook-reclaimed-1");
    make(&stuck.join("0"));
    fs::write(dir.join("other"), "x").unwrap();
    assert_eq!(settle(), [of_the_project.join("7.kept"), stuck.clone()]);
    assert!(!fixture.remove());
    let named = stuck.join("0.stuck");
    assert!(named.join("tool").exists() && !dir.join("other").exists());
    assert_eq!(kept(), [of_the_project.join("7.kept"), named.clone()]);
    assert!(names(&dir, &fixture.project, whose));
    // The other task has only what nobody keeps, and the last name is of none.
    let first = TaskId::new(3).unwrap();
    make(&of_the_project.join("3.kept/2"));
    make(&of_the_project.join("9"));
    make(&of_the_project.join("trial.kept/1"));
    let of_first = vec![of_the_project.join("3.kept/2")];
    assert_eq!(of_all(), [(first, of_first), (fixture.id, kept())]);
    let none = "none".parse().unwrap();
    assert_eq!(kept_of_all(&fixture.nook, &none), []);

    // Nobody can say whose it is without the mark.
    fs::remove_file(of_the_project.join("7.kept")).unwrap();
    let mark = fs::read(dir.join(MARK)).unwrap();
    fs::remove_file(dir.join(MARK)).unwrap();
    assert_eq!(settle(), Vec::<PathBuf>::new());
    assert!(named.join("tool").exists());

    fs::write(dir.join(MARK), mark).unwrap();
    // The directory itself stays if something else needs it.
    assert_eq!(settle(), [place]);
    assert!(!stuck.exists() && dir.exists());
    assert!(fixture.remove());
}

/// The agent can have deleted the directory, and nobody can say whose one without a mark is.
#[test]
fn the_configuration_for_git_goes_whatever_became_of_the_directory_and_only_for_this_task() {
    let fixture = Fixture::new();
    let of = |id| {
        let id = TaskId::new(id).unwrap();
        fixture.nook.git_config_of_agent(&fixture.project, id)
    };
    let is_removed = || {
        fs::write(of(7), "x").unwrap();
        let is_all = fixture.remove();
        assert!(!of(7).exists());
        is_all
    };
    let dir = fixture.create();
    fs::write(of(8), "x").unwrap();

    assert!(is_removed());
    assert!(!dir.exists());
    assert!(is_removed(), "there is no directory");
    fs::create_dir(&dir).unwrap();
    assert!(!is_removed(), "there is no mark");
    assert!(dir.exists());
    assert!(of(8).exists());

    let trial = create(&fixture.nook, &fixture.project, Whose::Trial).unwrap();
    remove(&fixture.nook, &fixture.project, Whose::Trial).unwrap();
    assert!(!trial.exists() && of(8).exists());
}

#[test]
fn a_link_in_place_of_the_directory_is_neither_used_nor_removed() {
    let fixture = Fixture::new();
    let dir = fixture.create();
    let mine = fixture.of_the_user();
    fs::copy(dir.join(MARK), mine.join(MARK)).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    symlink(&mine, &dir).unwrap();

    assert!(!fixture.remove());
    let error = create(&fixture.nook, &fixture.project, fixture.id).unwrap_err();

    assert!(error.to_string().contains("is a link"), "{error}");
    assert!(mine.join("file").exists());
    assert!(dir.is_symlink());
}

/// Only what Nook can look for and does not find is gone.
#[test]
fn a_directory_that_cannot_be_looked_up_does_not_count_as_removed() {
    let fixture = Fixture::new();
    let dir = fixture.create();
    assert!(fixture.remove());
    let of_the_project = dir.parent().unwrap();
    fs::remove_dir(of_the_project).unwrap();
    fs::write(of_the_project, "x").unwrap();

    assert!(!fixture.remove());
}

#[test]
fn a_file_in_place_of_the_directory_stays_as_it_is() {
    let fixture = Fixture::new();
    let dir = fixture.create();
    assert!(fixture.remove());
    fs::write(&dir, "x").unwrap();
    set_mode(&dir, 0o444);

    assert!(!fixture.remove());

    let mode = fs::metadata(&dir).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o444);
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn read_only_directories_go_too_and_so_does_the_directory_itself() {
    let fixture = Fixture::new();
    for mode in [0o500, 0o000] {
        let dir = fixture.create();
        let locked = dir.join("locked");
        fs::create_dir(&locked).unwrap();
        fs::write(locked.join("file"), "x").unwrap();
        set_mode(&locked, mode);
        set_mode(&dir, mode);

        assert!(fixture.remove(), "{mode:o}");

        assert!(!dir.exists());
    }
}

#[test]
fn the_next_run_can_write_whatever_became_of_the_directory_and_its_mark() {
    let fixture = Fixture::new();
    let dir = fixture.create();
    let mark = dir.join(MARK);
    fs::remove_file(&mark).unwrap();
    fs::create_dir_all(mark.join("inner")).unwrap();
    set_mode(&dir, 0o500);

    fixture.create();

    fs::write(dir.join("file"), "x").unwrap();
    assert!(fixture.remove());
}

/// Nothing can be written on a full disk, so the directory would lose its mark, and would
/// stay for ever.
#[test]
fn a_mark_that_is_right_is_not_written_again() {
    let fixture = Fixture::new();
    let mark = fixture.create().join(MARK);
    let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_hours(1);
    let file = fs::File::options().write(true).open(&mark).unwrap();
    file.set_modified(long_ago).unwrap();

    fixture.create();

    assert_eq!(fs::metadata(&mark).unwrap().modified().unwrap(), long_ago);
}

/// Whoever looks for what is left finds it by the mark.
#[cfg(target_os = "macos")]
#[test]
fn what_cannot_be_deleted_keeps_its_mark_and_can_be_removed_later() {
    let fixture = Fixture::new();
    let dir = fixture.create();
    let locked = dir.join("locked");
    fs::write(&locked, "x").unwrap();
    fs::write(dir.join("other"), "x").unwrap();
    let locked = nook_test_support::Locked::new(&dir, &locked);

    assert!(!fixture.remove());

    assert!(names(&dir, &fixture.project, fixture.id.into()));
    assert!(!dir.join("other").exists());
    drop(locked);
    assert!(fixture.remove());
    assert!(!dir.exists());
}

#[test]
fn what_is_taken_in_gets_a_place_of_its_own_and_goes_with_the_directory() {
    let fixture = Fixture::new();
    let worktree = fixture.home.path().join("worktree");
    let take_in = |whose| take_in(&fixture.nook, &fixture.project, whose, &worktree);
    take_in(Whose::Trial).expect_err("there is nothing yet");
    for number in ["1", "2"] {
        fs::create_dir(&worktree).unwrap();
        fs::write(worktree.join("file"), number).unwrap();
        set_mode(&worktree, 0o500);

        let place = take_in(fixture.id.into()).unwrap();

        assert!(!worktree.exists());
        assert_eq!(fs::read_to_string(place.join("file")).unwrap(), number);
    }

    assert!(fixture.remove());
    let tmp = fixture.nook.task_tmp(&fixture.project, fixture.id);
    assert!(!tmp.exists());
}
