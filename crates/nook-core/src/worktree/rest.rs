//! What Git leaves of a worktree that it has forgotten.
//!
//! Git cannot delete what is in a read-only directory, such as the modules that Go downloads.
//! Nook can, but nobody can delete a file with the flag `uchg` of macOS. The worktree is gone for
//! Git all the same, so nothing would come of failing: the next try would not find it.

use std::path::{Path, PathBuf};

use crate::Error;
use crate::delete::Deletion;
use crate::error::describe;
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::task_dir::{self, Whose};

/// How the text of [`delete`] begins.
pub(super) const LEFT: &str = "Nook could not delete ";

/// Whose directory for temporary files takes what cannot be deleted.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Keeper<'a> {
    pub(crate) nook: &'a NookDir,
    pub(crate) project: &'a ProjectName,
    pub(crate) whose: Whose,
}

/// Deletes the directory `dir`. Returns what could not be deleted, for the user.
///
/// With a `keeper`, `dir` is moved to its directory first. So its path is free for another
/// worktree, and whatever is left is tried again with that directory, also if Nook is killed
/// meanwhile.
pub(crate) fn delete(dir: &Path, keeper: Option<Keeper<'_>>) -> Option<String> {
    let moved = keeper.and_then(
        |Keeper {
             nook,
             project,
             whose,
         }| {
            std::fs::symlink_metadata(dir).ok()?;
            let moved = task_dir::take_in(nook, project, whose, dir);
            let log =
                |error: &Error| tracing::warn!(error = describe(error), "deleting it where it is");
            moved.inspect_err(log).ok()
        },
    );
    match moved {
        Some(moved) => delete_moved(&moved),
        None => delete_here(dir),
    }
}

/// Names the `places` from [`task_dir::settle`] for the user, if there are any.
pub(super) fn kept(places: &[PathBuf]) -> Option<String> {
    let places: Vec<_> = places.iter().map(|place| place.to_string_lossy()).collect();
    (!places.is_empty()).then(|| {
        format!(
            "{LEFT}{}: it moved this out of the worktree and cannot tell whether you need it, so \
             move what you need to another place, and delete the rest",
            places.join(", ")
        )
    })
}

/// Deletes `moved`, to which [`task_dir::take_in`] moved a directory, as [`delete`] does.
pub(super) fn delete_moved(moved: &Path) -> Option<String> {
    delete_here(moved).map(|left| format!("{left}; it tries again later"))
}

fn delete_here(dir: &Path) -> Option<String> {
    let mut deletion = Deletion::default();
    deletion.delete(dir);
    deletion.left().map(|left| format!("{LEFT}{left}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_nook_keeps_is_named_with_each_place() {
        assert_eq!(kept(&[]), None);
        let places = ["/t/7.kept/1", "/t/7.kept/2"].map(PathBuf::from);
        let says = kept(&places).unwrap();
        let start = "Nook could not delete /t/7.kept/1, /t/7.kept/2: it moved this out of";
        assert!(says.starts_with(start), "{says}");
    }
}
