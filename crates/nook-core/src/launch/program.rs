//! The program in which the steps of a daemon [wait](super::wait).
//!
//! It has to be the `nook` of the daemon itself. An update, a rollback, or Homebrew can put another
//! one in its place while tasks run, or delete it, and an older one does not know how to wait.

use std::fs::{self, Metadata};
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use crate::Error;
use crate::paths::NookDir;

/// The program that runs now. Fails if it is not known where it is, or it is gone.
#[cfg(not(test))]
pub(crate) fn running() -> io::Result<PathBuf> {
    if cfg!(target_os = "linux") {
        // This leads to the file of the running program, also once its path leads to another one.
        return Ok(Path::new("/proc/self/exe").to_owned());
    }
    // The path can be a link.
    fs::canonicalize(std::env::current_exe()?)
}

/// The unit tests run in a program that cannot wait.
#[cfg(test)]
#[expect(clippy::unnecessary_wraps, reason = "as above")]
pub(crate) fn running() -> io::Result<PathBuf> {
    Ok(nook_test_support::waiter())
}

/// The program in which steps wait.
#[derive(Debug)]
pub(crate) struct Program {
    path: PathBuf,
    /// Where it is too once another file is at `path`.
    kept: Option<Kept>,
}

/// The copy of a program.
#[derive(Debug)]
struct Kept {
    path: PathBuf,
    /// The file that was copied.
    file: FileId,
}

/// The device and the number of a file.
type FileId = (u64, u64);

impl Program {
    /// The program at `path`, whatever is there.
    pub(crate) fn at(path: PathBuf) -> Self {
        Self { path, kept: None }
    }

    /// Where the program is now. The copy is used only if it has to be, because macOS checks a new
    /// file for a while when it first starts from it.
    pub(crate) fn path(&self) -> &Path {
        let is_replaced =
            |kept: &&Kept| fs::metadata(&self.path).map_or(true, |now| id_of(&now) != kept.file);
        let kept = self.kept.as_ref().filter(is_replaced);
        kept.map_or(&self.path, |kept| &kept.path)
    }
}

fn id_of(file: &Metadata) -> FileId {
    (file.dev(), file.ino())
}

/// Like [`running`], for the daemon of `nook`, which holds the single-instance lock. What this
/// returns leads to the program for as long as the daemon runs. The daemon has to call this
/// as soon as it has the lock, because another `nook` can take the place of its own at any time.
///
/// # Errors
///
/// Fails if the program is not there anymore. No step could start then, so the daemon must not. The
/// next command starts one from the `nook` that is there by then.
pub(crate) fn of_daemon(nook: &NookDir) -> Result<Program, Error> {
    let program = found(running())?;
    if cfg!(target_os = "linux") {
        return Ok(Program::at(program));
    }
    Ok(keep(program, nook.daemon_program()))
}

/// The program that was `looked` for, or what the daemon says if it is not there.
fn found(looked: io::Result<PathBuf>) -> Result<PathBuf, Error> {
    let what = "could not find the nook of this daemon, which starts the steps of the tasks; was it \
                replaced or removed just now? Run the command again";
    looked.map_err(|error| Error::failed(what, error))
}

/// Keeps a copy of `program` as `kept`, in place of what an earlier daemon kept there. If this is not
/// possible, the program is only where it is.
fn keep(program: PathBuf, kept: PathBuf) -> Program {
    let put = put(&program, &kept).inspect_err(|error| {
        tracing::warn!(
            %error,
            "could not keep the program of this daemon; if nook is replaced while tasks run, \
             their next steps can fail"
        );
    });
    Program {
        path: program,
        kept: put.ok().map(|file| Kept { path: kept, file }),
    }
}

/// Makes `kept` a copy of `program`, and returns which file the program is. What is there stays
/// until the new one is complete, because it can be the last copy of nook, and the one that runs now.
///
/// It is no hard link. Whenever a name of a file goes, macOS can kill a program that starts from another
/// name of it at that moment, see `docs/platform-behavior.md`, section 22.
fn put(program: &Path, kept: &Path) -> io::Result<FileId> {
    let own = id_of(&fs::metadata(program)?);
    // A link is another file, also if it leads to the program.
    let is_own = |path: &Path| fs::symlink_metadata(path).is_ok_and(|there| id_of(&there) == own);
    if is_own(kept) {
        return Ok(own);
    }
    // Only the daemon that holds the lock writes here, but an earlier one can have been killed.
    let new = kept.with_extension("new");
    if !is_own(&new) {
        match fs::remove_file(&new) {
            // The copy would go into what is there, which can be the file of another program.
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        fs::copy(program, &new).inspect_err(|_| {
            // A part of a copy only takes space.
            let _ = fs::remove_file(&new);
        })?;
    }
    fs::rename(&new, kept)?;
    Ok(own)
}

#[cfg(test)]
mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use nook_test_support::TempHome;

    use super::*;

    /// Keeps `program` as `kept`. Returns where the program is before another one takes its place.
    fn keep(program: &Path, kept: &Path) -> PathBuf {
        let program = super::keep(program.to_owned(), kept.to_owned());
        program.path().to_owned()
    }

    #[test]
    fn the_program_of_the_daemon_stays_when_another_one_takes_its_place() {
        let home = TempHome::new();
        let [program, new, kept] = ["nook", "new", "kept"].map(|name| home.path().join(name));
        // An earlier daemon was of another version.
        fs::write(&kept, "earlier").unwrap();
        fs::write(&program, "own").unwrap();

        let own = super::keep(program.clone(), kept.clone());

        let inode = |path| fs::metadata(path).unwrap().ino();
        // macOS can kill what starts from a file that has another name, once that goes.
        assert_ne!(inode(&kept), inode(&program), "it is a copy");
        // Nothing starts from the copy before that is necessary.
        assert_eq!(own.path(), program);
        fs::write(&new, "new").unwrap();
        fs::rename(&new, &program).unwrap();
        assert_eq!(own.path(), kept);
        assert_eq!(fs::read_to_string(&kept).unwrap(), "own");
        fs::remove_file(&program).unwrap();
        assert_eq!(own.path(), kept);
        assert_eq!(fs::read_to_string(&kept).unwrap(), "own");
    }

    /// Such as a `nook` that is somewhere else. Whoever says where it is may replace it.
    #[test]
    fn a_program_without_a_copy_is_where_it_was() {
        let path = Path::new("/gone/nook");
        assert_eq!(Program::at(path.to_owned()).path(), path);
    }

    /// Such as when nook was uninstalled, and a person runs the copy that is left.
    #[test]
    fn a_daemon_that_runs_from_the_kept_program_does_not_lose_it() {
        for name in ["kept", "a link", "another name", "kept.new"] {
            let home = TempHome::new();
            let [kept, program] = ["kept", name].map(|name| home.path().join(name));
            match name {
                "kept" => fs::write(&kept, "own").unwrap(),
                // An earlier daemon was killed before it gave this one its name.
                "kept.new" => {
                    fs::write(&program, "own").unwrap();
                    fs::write(&kept, "earlier").unwrap();
                }
                _ => {
                    fs::write(&kept, "own").unwrap();
                    if name == "a link" {
                        symlink(&kept, &program).unwrap();
                    } else {
                        fs::hard_link(&kept, &program).unwrap();
                    }
                }
            }
            let inode = |path| fs::metadata(path).unwrap().ino();
            let own = inode(&program);

            // Only `kept.new` gets another name.
            let expected = if name == "kept.new" { &kept } else { &program };
            assert_eq!(&keep(&program, &kept), expected, "{name}");

            assert_eq!(fs::read_to_string(&kept).unwrap(), "own", "{name}");
            assert_eq!(inode(&kept), own, "{name}");
        }
    }

    /// The program that the link leads to can go, and what is kept must stay then.
    #[test]
    fn a_link_in_place_of_the_kept_program_is_replaced_and_not_what_it_leads_to() {
        for of_the_program in [true, false] {
            let home = TempHome::new();
            let [program, other, kept] = ["nook", "other", "kept"].map(|it| home.path().join(it));
            fs::write(&program, "own").unwrap();
            fs::write(&other, "other").unwrap();
            symlink(if of_the_program { &program } else { &other }, &kept).unwrap();

            keep(&program, &kept);

            fs::remove_file(&program).unwrap();
            assert_eq!(fs::read_to_string(&kept).unwrap(), "own");
            assert_eq!(fs::read_to_string(&other).unwrap(), "other");
        }
    }

    #[test]
    fn what_a_daemon_left_that_was_killed_meanwhile_is_not_used() {
        let home = TempHome::new();
        let [program, new, kept, other] =
            ["nook", "kept.new", "kept", "other"].map(|name| home.path().join(name));
        fs::write(&program, "own").unwrap();
        fs::write(&other, "other").unwrap();
        fs::hard_link(&other, &new).unwrap();

        keep(&program, &kept);

        assert_eq!(fs::read_to_string(&kept).unwrap(), "own");
        assert_eq!(fs::read_to_string(&other).unwrap(), "other");
        assert!(!new.exists());
    }

    /// As on a full disk. A directory cannot be copied like a file.
    #[test]
    fn what_is_kept_stays_if_the_new_one_cannot_be_made() {
        let home = TempHome::new();
        let [program, kept] = ["nook", "kept"].map(|name| home.path().join(name));
        fs::create_dir(&program).unwrap();
        fs::write(&kept, "earlier").unwrap();

        assert_eq!(keep(&program, &kept), program);

        assert_eq!(fs::read_to_string(&kept).unwrap(), "earlier");
        assert!(!home.path().join("kept.new").exists());
    }

    #[test]
    fn a_program_that_cannot_be_copied_is_used_where_it_is() {
        let home = TempHome::new();
        let program = home.path().join("nook");
        fs::write(&program, "own").unwrap();

        let no_directory = home.path().join("gone/kept");
        assert_eq!(keep(&program, &no_directory), program);
        // What is there cannot be removed, and nothing is written into it.
        let locked = home.path().join("locked");
        fs::create_dir(&locked).unwrap();
        fs::write(locked.join("kept"), "earlier").unwrap();
        fs::set_permissions(&locked, Permissions::from_mode(0o555)).unwrap();
        let used = keep(&program, &locked.join("kept"));
        fs::set_permissions(&locked, Permissions::from_mode(0o755)).unwrap();
        assert_eq!(used, program);
        let there = fs::read_to_string(locked.join("kept")).unwrap();
        assert_eq!(there, "earlier");
    }

    #[test]
    fn the_copy_of_a_program_can_run_also_from_another_disk() {
        let home = TempHome::new();
        let kept = home.path().join("kept");
        // It is on the disk of the system.
        let program = Path::new("/bin/ls");

        assert_eq!(keep(program, &kept), program);

        assert_eq!(fs::read(&kept).unwrap(), fs::read(program).unwrap());
        let mode = fs::metadata(&kept).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o111);
    }

    #[test]
    fn a_daemon_whose_program_is_gone_says_so_and_what_to_do() {
        let error = found(Err(io::ErrorKind::NotFound.into())).unwrap_err();
        let error = crate::error::describe(&error);
        assert!(error.contains("could not find the nook"), "{error}");
        assert!(error.contains("Run the command again: "), "{error}");
    }

    #[test]
    fn only_macos_needs_a_copy() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        fs::create_dir_all(nook.root()).unwrap();

        let program = of_daemon(&nook).unwrap();

        let kept = nook.daemon_program();
        assert_eq!(kept.exists(), !cfg!(target_os = "linux"));
        assert_eq!(program.kept.is_some(), kept.exists());
        assert_eq!(program.path(), running().unwrap());
    }
}
