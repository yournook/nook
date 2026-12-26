//! Whether a worktree is gone, or only cannot be seen now, for example because its disk is away.
//! What is in it can be work that is nowhere else, so nobody may take the one for the other.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

/// Whether nothing is at the path `worktree`.
///
/// # Errors
///
/// Says what cannot be read if nobody can tell: the path cannot be looked up, or it is a link, or
/// below one, that leads nowhere.
pub(crate) fn is_gone(worktree: &Path) -> Result<bool, String> {
    for path in worktree.ancestors() {
        match fs::symlink_metadata(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{} cannot be read: {error}", path.display())),
            // It can be a link.
            Ok(_) => {
                return fs::metadata(path).map(|_| path != worktree).map_err(|error| {
                    format!(
                        "the link {} cannot be followed: {error}; bring back what it leads to, or \
                         delete the link if that is gone for good",
                        path.display()
                    )
                });
            }
        }
    }
    // Only a path that is not absolute ends without a directory.
    Ok(false)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::Path;

    use nook_test_support::TempHome;

    use super::is_gone;

    #[test]
    fn only_what_is_proved_to_be_gone_is_gone() {
        let home = TempHome::new();
        let path = |name: &str| home.path().join(name);
        fs::create_dir_all(path("disk/there")).unwrap();
        symlink(path("disk"), path("link")).unwrap();
        for there in ["disk/there", "link/there", "link"] {
            assert_eq!(is_gone(&path(there)), Ok(false), "{there}");
        }
        for gone in ["disk/gone", "gone/too", "link/gone"] {
            assert_eq!(is_gone(&path(gone)), Ok(true), "{gone}");
        }
        // Nobody knows where it would be.
        assert_eq!(is_gone(Path::new("no/such/path")), Ok(false));

        // The disk is away.
        fs::rename(path("disk"), path("away")).unwrap();
        let link = path("link");
        for unknown in ["link", "link/there", "link/there/below"] {
            let why = is_gone(&path(unknown)).unwrap_err();
            let says = format!("the link {} cannot be followed: ", link.display());
            assert!(why.starts_with(&says), "{unknown}: {why}");
        }
        // Something else is in its place.
        fs::write(path("disk"), "").unwrap();
        let unknown = path("disk/there");
        let why = is_gone(&unknown).unwrap_err();
        let says = format!("{} cannot be read: ", unknown.display());
        assert!(why.starts_with(&says), "{why}");
    }
}
