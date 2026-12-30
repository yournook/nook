//! Creating the places of [`NookDir`], and looking what is there.

use std::path::Path;
use std::{fs, io};

use crate::Error;
use crate::system::files::is_gone;
use crate::system::private;
use nook_protocol::project::ProjectName;

pub use nook_protocol::paths::*;

/// Creates the data directory `nook`, readable only by its owner, if it does not
/// exist. The mode of an existing directory is left as it is.
///
/// # Errors
///
/// Returns the I/O error if the directory cannot be created.
pub fn create(nook: &NookDir) -> io::Result<()> {
    private::create_dir(nook.root())
}

/// Whether `project` has its database in `nook`. It has none before its first task.
///
/// # Errors
///
/// Returns [`Error::EventStore`] if nobody can tell, and says why and what to do. That is so if
/// the look fails, if the `nook.db` of the project is a link that leads nowhere, and if its
/// directory is a link to a place without a `nook.db`: an empty directory is left where a disk
/// was mounted. A link further up, such as `~/.nook/projects`, is not looked at. Otherwise no
/// new project could get its first task there.
pub(crate) fn has_database(nook: &NookDir, project: &ProjectName) -> Result<bool, Error> {
    let unclear = |why: String| Error::EventStore {
        what: format!("nobody can tell whether the project {project} has tasks"),
        source: why.into(),
    };
    if !is_gone(&nook.database(project)).map_err(unclear)? {
        return Ok(true);
    }
    let dir = nook.project_dir(project);
    let Ok(target) = fs::read_link(&dir) else {
        return Ok(false);
    };
    Err(unclear(format!(
        "the link {} leads to {}, which has no nook.db; bring back the disk that has it, or \
             delete the link if that is gone for good",
        dir.display(),
        target.display()
    )))
}

/// Whether something is at `path`, or at the place that a link there leads to.
///
/// [`Path::exists`] also says no if nobody can tell, so a test refuses it. A link that leads nowhere
/// counts as missing here. Where it can lead to work on a disk that is away, as in a worktree, ask
/// with [`is_gone`].
///
/// # Errors
///
/// Fails if `path` cannot be looked up, for example because a directory above it cannot be read.
pub(crate) fn is_there(path: &Path) -> Result<bool, Error> {
    match path.try_exists() {
        // A file is above it.
        Err(error) if error.kind() == io::ErrorKind::NotADirectory => Ok(false),
        found => found.map_err(|error| {
            let what = format!("could not find out whether {} is there", path.display());
            Error::failed(what, error)
        }),
    }
}

#[cfg(test)]
mod tests;
