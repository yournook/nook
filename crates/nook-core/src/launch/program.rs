//! The program in which the steps of a daemon [wait](super::wait).
//!
//! It has to be the `nook` of the daemon itself. An update, a rollback, or Homebrew can put another
//! one in its place while tasks run, or delete it, and an older one does not know how to wait.

use std::fs;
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

/// Like [`running`], for the daemon of `nook`, which holds the single-instance lock. The path that
/// this returns stays that of the program for as long as the daemon runs. The daemon has to call this
/// as soon as it has the lock, because another `nook` can take the place of its own at any time.
///
/// # Errors
///
/// Fails if the program is not there anymore. No step could start then, so the daemon must not. The
/// next command starts one from the `nook` that is there by then.
pub(crate) fn of_daemon(nook: &NookDir) -> Result<PathBuf, Error> {
    let program = found(running())?;
    if cfg!(target_os = "linux") {
        return Ok(program);
    }
    Ok(keep(&program, &nook.daemon_program()))
}

/// The program that was `looked` for, or what the daemon says if it is not there.
fn found(looked: io::Result<PathBuf>) -> Result<PathBuf, Error> {
    let what = "could not find the nook of this daemon, which starts the steps of the tasks; was it \
                replaced or removed just now? Run the command again";
    looked.map_err(|error| Error::failed(what, error))
}

/// Gives the file `program` the second name `kept`, in place of what an earlier daemon kept there.
/// Returns that name, or `program` if this is not possible.
fn keep(program: &Path, kept: &Path) -> PathBuf {
    match put(program, kept) {
        Ok(()) => kept.to_owned(),
        Err(error) => {
            tracing::warn!(
                %error,
                "could not keep the program of this daemon; if nook is replaced while tasks run, \
                 their next steps can fail"
            );
            program.to_owned()
        }
    }
}

/// Makes `kept` a name of the file `program`. What is there stays until the new one is complete,
/// because it can be the last copy of nook, and the one that runs now.
fn put(program: &Path, kept: &Path) -> io::Result<()> {
    let own = fs::metadata(program)?;
    // A link is another file, also if it leads to the program.
    let is_own = |path: &Path| {
        fs::symlink_metadata(path)
            .is_ok_and(|there| (there.dev(), there.ino()) == (own.dev(), own.ino()))
    };
    if is_own(kept) {
        return Ok(());
    }
    // Only the daemon that holds the lock writes here, but an earlier one can have been killed.
    let new = kept.with_extension("new");
    if !is_own(&new) {
        match fs::remove_file(&new) {
            // The copy would go into what is there, which can be the file of another program.
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        // The other directory can be on another disk.
        fs::hard_link(program, &new)
            .or_else(|_| fs::copy(program, &new).map(drop))
            .inspect_err(|_| {
                // A part of a copy only takes space.
                let _ = fs::remove_file(&new);
            })?;
    }
    fs::rename(&new, kept)
}

#[cfg(test)]
mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use nook_test_support::TempHome;

    use super::*;

    #[test]
    fn the_program_of_the_daemon_stays_when_another_one_takes_its_place() {
        let home = TempHome::new();
        let [program, new, kept] = ["nook", "new", "kept"].map(|name| home.path().join(name));
        // An earlier daemon was of another version.
        fs::write(&kept, "earlier").unwrap();
        fs::write(&program, "own").unwrap();

        assert_eq!(keep(&program, &kept), kept);

        let inode = |path| fs::metadata(path).unwrap().ino();
        assert_eq!(inode(&kept), inode(&program), "it is no copy");
        fs::write(&new, "new").unwrap();
        fs::rename(&new, &program).unwrap();
        assert_eq!(fs::read_to_string(&kept).unwrap(), "own");
        fs::remove_file(&program).unwrap();
        assert_eq!(fs::read_to_string(&kept).unwrap(), "own");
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

            assert_eq!(keep(&program, &kept), kept, "{name}");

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

            assert_eq!(keep(&program, &kept), kept);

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

        assert_eq!(keep(&program, &kept), kept);

        assert_eq!(fs::read_to_string(&kept).unwrap(), "own");
        assert_eq!(fs::read_to_string(&other).unwrap(), "other");
        assert!(!new.exists());
    }

    /// As on a full disk. A directory can neither be linked nor copied.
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
    fn without_a_second_name_the_program_is_used_where_it_is() {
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

    /// As between two disks, where the system makes no second name.
    #[test]
    fn a_program_that_can_have_no_second_name_is_copied() {
        let home = TempHome::new();
        let kept = home.path().join("kept");
        // It is on the disk of the system, and nobody but the superuser can link to it.
        let program = Path::new("/bin/ls");

        assert_eq!(keep(program, &kept), kept);

        assert_eq!(fs::read(&kept).unwrap(), fs::read(program).unwrap());
    }

    #[test]
    fn a_daemon_whose_program_is_gone_says_so_and_what_to_do() {
        let error = found(Err(io::ErrorKind::NotFound.into())).unwrap_err();
        let error = crate::error::describe(&error);
        assert!(error.contains("could not find the nook"), "{error}");
        assert!(error.contains("Run the command again: "), "{error}");
    }

    #[test]
    fn only_macos_needs_a_second_name() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        fs::create_dir_all(nook.root()).unwrap();

        let program = of_daemon(&nook).unwrap();

        let kept = nook.daemon_program();
        assert_eq!(kept.exists(), !cfg!(target_os = "linux"));
        let expected = if kept.exists() {
            kept
        } else {
            running().unwrap()
        };
        assert_eq!(program, expected);
    }
}
