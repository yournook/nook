//! The project whose board was open last, which `nook` shows first where the current
//! directory does not choose one.
//!
//! Every terminal UI writes it when another board is opened, so of several that are
//! open the last one that changed its board wins.

use std::fs;

use nook_core::paths::NookDir;
use nook_core::project::ProjectName;

/// The project that was saved last, also if it was removed since. A file that cannot
/// be read is like none, because all that is lost is where to begin.
pub(crate) fn load(nook: &NookDir) -> Option<ProjectName> {
    let text = fs::read_to_string(nook.last_project()).ok()?;
    text.trim().parse().ok()
}

/// Saves `project` as the one whose board was open last. Nothing is said if that
/// fails, for the same reason.
pub(crate) fn save(nook: &NookDir, project: &ProjectName) {
    let _ = fs::write(nook.last_project(), format!("{project}\n"));
}

#[cfg(test)]
mod tests {
    use nook_core::paths::NookDir;
    use nook_test_support::TempHome;

    use super::{load, save};

    #[test]
    fn what_was_saved_last_is_loaded_and_a_damaged_file_is_like_none() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        nook.create().unwrap();
        assert_eq!(load(&nook), None);

        for name in ["website-k3x9", "app"] {
            save(&nook, &name.parse().unwrap());
            assert_eq!(load(&nook), Some(name.parse().unwrap()));
        }

        for damaged in [&b""[..], b"Not a name", b"\xff"] {
            std::fs::write(nook.last_project(), damaged).unwrap();
            assert_eq!(load(&nook), None);
        }
    }
}
