//! The program in which the steps of a daemon [wait](super::wait).
//!
//! It has to be the `nook` of the daemon itself. An update, a rollback, or Homebrew can put another
//! one in its place while tasks run, or delete it, and an older one does not know how to wait.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::paths::NookDir;

/// The program that runs now, or `None` if its path is not known.
#[cfg(not(test))]
pub(crate) fn running() -> Option<PathBuf> {
    if cfg!(target_os = "linux") {
        // This leads to the file of the running program, also once its path leads to another one.
        return Some(Path::new("/proc/self/exe").to_owned());
    }
    // The path can be a link.
    fs::canonicalize(std::env::current_exe().ok()?).ok()
}

/// The unit tests run in a program that cannot wait.
#[cfg(test)]
#[expect(clippy::unnecessary_wraps, reason = "as above")]
pub(crate) fn running() -> Option<PathBuf> {
    Some(nook_test_support::waiter())
}

/// Like [`running`], for the daemon of `nook`, which holds the single-instance lock. The path that
/// this returns stays that of the program for as long as the daemon runs.
pub(crate) fn of_daemon(nook: &NookDir) -> Option<PathBuf> {
    let program = running()?;
    if cfg!(target_os = "linux") {
        return Some(program);
    }
    Some(keep(&program, &nook.daemon_program()))
}

/// Gives the file `program` the second name `kept`, in place of what an earlier daemon kept there.
/// Returns that name, or `program` if this is not possible.
fn keep(program: &Path, kept: &Path) -> PathBuf {
    let keep = || {
        match fs::remove_file(kept) {
            // The copy would go into what is there, which can be the file of another program.
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        // The other directory can be on another disk.
        fs::hard_link(program, kept).or_else(|_| fs::copy(program, kept).map(drop))
    };
    match keep() {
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

#[cfg(test)]
mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};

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
