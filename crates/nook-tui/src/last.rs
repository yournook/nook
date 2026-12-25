//! The project whose board was open last, which `nook` shows first where the current
//! directory does not choose one.
//!
//! Every terminal UI writes it when another board is opened, so of several that are
//! open the last one that changed its board wins. Each machine has other projects, so there
//! is a file for each.

use std::fs;
use std::path::{Path, PathBuf};

use nook_client::Address;
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;

/// The file in `nook` for the projects of the daemon at `address`.
pub(crate) fn file(nook: &NookDir, address: &Address) -> PathBuf {
    match address {
        Address::Local(_) => nook.last_project(),
        Address::Ssh(host) => nook.last_project_on(&host.to_string()),
    }
}

/// The project that was saved last in `file`, also if it was removed since. A file that
/// cannot be read is like none, because all that is lost is where to begin.
pub(crate) fn load(file: &Path) -> Option<ProjectName> {
    let text = fs::read_to_string(file).ok()?;
    text.trim().parse().ok()
}

/// Saves `project` as the one whose board was open last. Nothing is said if that
/// fails, for the same reason.
pub(crate) fn save(file: &Path, project: &ProjectName) {
    let _ = fs::write(file, format!("{project}\n"));
}

#[cfg(test)]
mod tests {
    use nook_client::ssh::Host;
    use nook_core::paths::NookDir;
    use nook_test_support::TempHome;

    use super::{file, load, save};

    #[test]
    fn what_was_saved_last_is_loaded_and_a_damaged_file_is_like_none() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        nook.create().unwrap();
        let last = file(&nook, &(&nook).into());
        assert_eq!(load(&last), None);

        for name in ["website-k3x9", "app"] {
            save(&last, &name.parse().unwrap());
            assert_eq!(load(&last), Some(name.parse().unwrap()));
        }

        for damaged in [&b""[..], b"Not a name", b"\xff"] {
            std::fs::write(&last, damaged).unwrap();
            assert_eq!(load(&last), None);
        }
    }

    #[test]
    fn each_machine_has_a_project_that_was_open_last() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        nook.create().unwrap();
        let on = |host| file(&nook, &Host::new(host, &nook).unwrap().into());
        let files = [
            file(&nook, &(&nook).into()),
            on("build"),
            on("ssh://me@build:22"),
        ];
        for (file, name) in files.iter().zip(["one", "two", "three"]) {
            save(file, &name.parse().unwrap());
        }
        for (file, name) in files.iter().zip(["one", "two", "three"]) {
            assert_eq!(load(file), Some(name.parse().unwrap()));
        }
    }
}
