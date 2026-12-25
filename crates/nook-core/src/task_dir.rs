//! The directory for the temporary files of one task, with a file that says whose it is.
//!
//! Every step gets it as `TMPDIR`. Without it, all tasks and all other programs of the user
//! share one directory, and nothing there says which task made what. Nook removes only a
//! directory with the file that names the task.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::paths::NookDir;
use crate::private;
use crate::project::ProjectName;
use crate::task::TaskId;

/// The file in the directory that names the task.
const MARK: &str = ".nook-task";

/// What [`MARK`] has.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Mark {
    project: String,
    task: TaskId,
}

/// Makes the directory of task `id` with its mark, or only the mark if the directory is there.
/// A program can have emptied the directory since the last run.
///
/// # Errors
///
/// Fails if something else is at its path, or if it cannot be written.
pub(crate) fn create(nook: &NookDir, project: &ProjectName, id: TaskId) -> Result<PathBuf, Error> {
    let dir = nook.task_tmp(project, id);
    let failed = |error| Error::failed(format!("could not prepare {}", dir.display()), error);
    private::create_dir(&dir).map_err(failed)?;
    if !is_dir(&dir) {
        return Err(Error::other(format!(
            "{} is a link, so nook does not use it for temporary files; delete it",
            dir.display()
        )));
    }
    let mark = Mark {
        project: project.as_str().to_owned(),
        task: id,
    };
    let mark = serde_json::to_vec(&mark).expect("a name and a number are valid JSON");
    write_new(&dir.join(MARK), &mark).map_err(failed)?;
    Ok(dir)
}

/// Writes `contents` to a new file at `path`, in place of the one there. The agent can write in
/// the directory, so this never writes through a link.
fn write_new(path: &Path, contents: &[u8]) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = private::file().write(true).create_new(true).open(path)?;
    file.write_all(contents)
}

/// Removes the directory of task `id` with everything in it, and never follows a link in it.
/// Returns whether nothing is left. A directory without the mark of this task stays, because it
/// may not be Nook's.
///
/// # Errors
///
/// Fails if something in the directory cannot be deleted. The mark can be gone by then, so it is
/// written again, and the next call goes on.
pub fn remove(nook: &NookDir, project: &ProjectName, id: TaskId) -> Result<bool, Error> {
    let dir = nook.task_tmp(project, id);
    match fs::symlink_metadata(&dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        _ if !names(&dir, project, id) => return Ok(false),
        _ => {}
    }
    remove_all(&dir).map_err(|error| {
        if let Err(error) = create(nook, project, id) {
            tracing::warn!(%error, "could not mark the temporary files of a task again");
        }
        Error::failed(format!("could not delete {}", dir.display()), error)
    })?;
    Ok(true)
}

/// Deletes the directory `dir`, if there is one, with everything in it. A link is deleted
/// itself, also if it takes the place of a directory meanwhile.
pub(crate) fn remove_all(dir: &Path) -> io::Result<()> {
    match fs::remove_dir_all(dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

/// Whether `dir` is a directory and no link, and has a mark that names task `id`.
fn names(dir: &Path, project: &ProjectName, id: TaskId) -> bool {
    let mark = dir.join(MARK);
    let is_file = fs::symlink_metadata(&mark).is_ok_and(|mark| mark.is_file());
    if !is_dir(dir) || !is_file {
        return false;
    }
    let mark = fs::read(&mark).ok();
    let mark: Option<Mark> = mark.and_then(|mark| serde_json::from_slice(&mark).ok());
    mark.is_some_and(|mark| mark.project == project.as_str() && mark.task == id)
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

        fn remove(&self) -> bool {
            remove(&self.nook, &self.project, self.id).unwrap()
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

    #[test]
    fn what_could_not_be_deleted_can_be_removed_later() {
        let fixture = Fixture::new();
        let dir = fixture.create();
        let locked = dir.join("locked");
        fs::create_dir(&locked).unwrap();
        fs::write(locked.join("file"), "x").unwrap();
        let set = |mode| fs::set_permissions(&locked, fs::Permissions::from_mode(mode)).unwrap();
        set(0o500);
        if fs::write(locked.join("probe"), "").is_ok() {
            // Nothing is locked for root.
            return;
        }

        remove(&fixture.nook, &fixture.project, fixture.id).unwrap_err();

        set(0o700);
        assert!(fixture.remove());
        assert!(!dir.exists());
    }
}
