use std::path::Path;
use std::{fs, io};

use crate::Error;
use crate::system::files::is_gone;
use crate::system::private;
use nook_protocol::project::ProjectName;

pub use nook_protocol::paths::*;

/// Readable only by its owner. The mode of an existing directory is left as it is.
pub fn create(nook: &NookDir) -> io::Result<()> {
    private::create_dir(nook.root())
}

/// A project has no database before its first task.
///
/// Fails if nobody can tell: the `nook.db` is a link that leads nowhere, or its directory is a link
/// to a place without one, as where a disk was mounted. A link further up is not looked at, or no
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

/// [`Path::exists`] also says no if nobody can tell, so a test refuses it. A link that leads
/// nowhere counts as missing here. Where it can lead to work on a disk that is away, ask with
/// [`is_gone`].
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
