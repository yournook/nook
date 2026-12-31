//! Whether a worktree is gone, or only cannot be seen now, for example because its disk is away. It
//! can have work that is nowhere else, so nobody may take the one for the other.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

/// Fails if nobody can tell: the path cannot be looked up, or a link in it leads nowhere.
pub(crate) fn is_gone(worktree: &Path) -> Result<bool, String> {
    for path in worktree.ancestors() {
        match fs::symlink_metadata(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{} cannot be read: {error}", path.display())),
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
mod tests;
