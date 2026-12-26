//! The directory for the temporary files of one task, with a file that says whose it is.
//!
//! Every step gets it as `TMPDIR`. Without it, all tasks and all other programs of the user
//! share one directory, and nothing there says which task made what. Nook removes only a
//! directory with the file that names the task, and with it the configuration next to it that
//! keeps the Git of the agent from pushing.
//!
//! The [trials](crate::trial) of a project share such a directory, in which each has one of its
//! own. It is not in that of the trial, because it can have to stay longer.

pub(crate) mod trash;

use std::collections::BTreeSet;
use std::ffi::{CStr, OsStr};
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use rustix::fs::CWD;
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::delete::{Deletion, make_writable, remove_all};
use crate::paths::NookDir;
use crate::private;
use crate::project::ProjectName;
use crate::task::TaskId;

/// The file in the directory that names the task.
pub(crate) const MARK: &str = ".nook-task";

/// [`MARK`] as the system takes it.
const MARK_ENTRY: &CStr = c".nook-task";

/// What [`MARK`] has.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Mark {
    project: String,
    /// 0 for the trial of the project, as in `NOOK_TASK_ID`.
    task: u64,
}

/// Whose directory it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Whose {
    Task(TaskId),
    /// That of the trials of the project, of which one runs at a time.
    Trial,
}

impl From<TaskId> for Whose {
    fn from(id: TaskId) -> Self {
        Self::Task(id)
    }
}

impl fmt::Display for Whose {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Task(id) => write!(f, "task {id}"),
            Self::Trial => f.write_str("the trial"),
        }
    }
}

impl Whose {
    /// Its `NOOK_TASK_ID`.
    pub(crate) fn number(self) -> u64 {
        match self {
            Self::Task(id) => id.get(),
            Self::Trial => 0,
        }
    }

    fn dir(self, nook: &NookDir, project: &ProjectName) -> PathBuf {
        match self {
            Self::Task(id) => nook.task_tmp(project, id),
            Self::Trial => nook.trial_tmp(project),
        }
    }
}

/// Makes the directory of a task with its mark, or only what is missing. A program can have
/// emptied the directory since the last run, or have made it read-only.
///
/// # Errors
///
/// Fails if something else is at its path, or if it cannot be written.
pub(crate) fn create(
    nook: &NookDir,
    project: &ProjectName,
    whose: impl Into<Whose>,
) -> Result<PathBuf, Error> {
    let whose = whose.into();
    let dir = whose.dir(nook, project);
    let failed = |error| Error::failed(format!("could not prepare {}", dir.display()), error);
    private::create_dir(&dir).map_err(failed)?;
    if !is_dir(&dir) {
        return Err(Error::other(format!(
            "{} is a link, so nook does not use it for temporary files; delete it",
            dir.display()
        )));
    }
    make_writable(CWD, &dir).map_err(|error| failed(error.into()))?;
    // On a full disk, writing it again would only lose it.
    if names(&dir, project, whose) {
        return Ok(dir);
    }
    let mark = Mark {
        project: project.as_str().to_owned(),
        task: whose.number(),
    };
    let mark = serde_json::to_vec(&mark).expect("a name and a number are valid JSON");
    write_new(&dir.join(MARK), &mark).map_err(failed)?;
    Ok(dir)
}

/// Writes `contents` to a new file at `path`, in place of the one there. The agent can write in
/// the directory, so this never writes through a link.
fn write_new(path: &Path, contents: &[u8]) -> io::Result<()> {
    remove_all(path)?;
    let mut file = private::file().write(true).create_new(true).open(path)?;
    file.write_all(contents)
}

/// Removes the directory of a task with everything in it, and never follows a link in it.
/// Returns `None` and leaves the directory if it does not have the mark of this task, because it
/// may not be Nook's. The [configuration for the Git](NookDir::git_config_of_agent) of its agent
/// goes in each case.
///
/// If something cannot be deleted, the rest goes all the same. The mark goes last, so it is still
/// there then, also if Nook is killed meanwhile, and the next call goes on.
///
/// What Nook has moved there out of the worktree goes only if it is [cleared](trash). The rest
/// moves to where nothing deletes it, or stays with the mark if it cannot be moved. The caller holds
/// the [`ProjectLock`](crate::lock::ProjectLock) of the project, so nobody decides about it now.
pub(crate) fn remove(nook: &NookDir, project: &ProjectName, whose: Whose) -> Option<Deletion> {
    let dir = whose.dir(nook, project);
    let mut deletion = Deletion::default();
    // Before the directory, whose mark says until the end that something is left.
    if let Whose::Task(id) = whose {
        deletion.delete(&nook.git_config_of_agent(project, id));
    }
    if fs::symlink_metadata(&dir).is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
        return Some(deletion);
    }
    // Without permissions, not even its mark can be read.
    let _ = make_writable(CWD, &dir);
    if !names(&dir, project, whose) {
        return None;
    }
    match trash::settle_all(&dir, &mut deletion) {
        Ok(stuck) => {
            for (name, error) in &stuck {
                deletion.keep(&dir.join(OsStr::from_bytes(name.to_bytes())), *error);
            }
            let stuck = stuck.iter().map(|(name, _)| &**name);
            let stay: Vec<&CStr> = stuck.chain([MARK_ENTRY]).collect();
            deletion.delete_others(&dir, &stay);
        }
        Err(error) => deletion.keep(&dir, error),
    }
    if deletion.left().is_none() {
        deletion.delete(&dir);
    }
    Some(deletion)
}

/// What Nook has moved out of a worktree of `whose` and never deletes, as far as a person has not
/// moved it away or deleted it. What Nook still decides about is not in it.
pub(crate) fn kept(nook: &NookDir, project: &ProjectName, whose: Whose) -> Vec<PathBuf> {
    let dir = whose.dir(nook, project);
    let mut all = trash::all_kept(&dir);
    all.extend(trash::all_stuck(&dir));
    all
}

/// What is [`kept`] of each task of `project`, if it is any, ordered by ID.
pub(crate) fn kept_of_all(nook: &NookDir, project: &ProjectName) -> Vec<(TaskId, Vec<PathBuf>)> {
    // Without this directory, no task has ever had one. If it cannot be read, no task can run.
    let entries = fs::read_dir(nook.tmp().join(project.as_str()));
    let names = entries.into_iter().flatten().flatten();
    let ids = names.filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        name.strip_suffix(".kept").unwrap_or(&name).parse().ok()
    });
    let ids: BTreeSet<TaskId> = ids.collect();
    let all = { ids.into_iter() }.map(|id| (id, kept(nook, project, id.into())));
    all.filter(|(_, kept)| !kept.is_empty()).collect()
}

/// Does with what Nook has moved out of a worktree of `whose` what [`remove`] does, also if the
/// directory has to stay longer. Returns everything that a person has to look at: what is kept, and
/// each directory with something that could not be moved there. Under the same lock as [`remove`].
pub(crate) fn settle(nook: &NookDir, project: &ProjectName, whose: Whose) -> Vec<PathBuf> {
    let dir = whose.dir(nook, project);
    let mut stuck = Vec::new();
    let _ = make_writable(CWD, &dir);
    // `remove` says what cannot be deleted or listed, and deletes nothing then.
    if names(&dir, project, whose)
        && let Ok(found) = trash::settle_all(&dir, &mut Deletion::default())
    {
        let paths = found
            .iter()
            .map(|(name, _)| OsStr::from_bytes(name.to_bytes()));
        stuck.extend(paths.map(|name| dir.join(name)));
    }
    let mut all = trash::all_kept(&dir);
    all.append(&mut stuck);
    all
}

/// Moves `dir`, which could not be deleted, into the directory of a task, so that its path is free
/// and that [`remove`] tries again. Returns where it is.
///
/// # Errors
///
/// Fails if the directory of the task cannot be prepared, or if `dir` cannot be moved. A link to
/// a directory cannot, because what it leads to would stay where it is.
pub(crate) fn take_in(
    nook: &NookDir,
    project: &ProjectName,
    whose: Whose,
    dir: &Path,
) -> Result<PathBuf, Error> {
    let failed = |error| Error::failed(format!("could not move {}", dir.display()), error);
    if !is_dir(dir) {
        return Err(failed(io::ErrorKind::NotADirectory.into()));
    }
    // A directory that is not writable cannot be moved to another one.
    make_writable(CWD, dir).map_err(|error| failed(error.into()))?;
    let own = create(nook, project, whose)?;
    // What an earlier worktree of the task left can still be there.
    let is_free = |place: &PathBuf| fs::symlink_metadata(place).is_err();
    let mut places = (1..).map(|number| own.join(format!(".nook-left-{number}")));
    let place = places.find(is_free).expect("there is always another one");
    fs::rename(dir, &place).map_err(failed)?;
    Ok(place)
}

/// Whether `dir` is a directory and no link, and has a mark that says that it is of `whose`.
fn names(dir: &Path, project: &ProjectName, whose: Whose) -> bool {
    let mark = dir.join(MARK);
    let is_file = fs::symlink_metadata(&mark).is_ok_and(|mark| mark.is_file());
    if !is_dir(dir) || !is_file {
        return false;
    }
    let mark = fs::read(&mark).ok();
    let mark: Option<Mark> = mark.and_then(|mark| serde_json::from_slice(&mark).ok());
    mark.is_some_and(|mark| mark.project == project.as_str() && mark.task == whose.number())
}

/// Whether `path` itself is a directory, and no link to one.
fn is_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|found| found.is_dir())
}

#[cfg(test)]
mod tests {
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
}
