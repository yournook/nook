//! Where Git looks for the objects of a repository.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use crate::Error;
use crate::system::files::{canonical, file_error, read_if_exists};

/// The file that names other directories with objects.
pub(crate) const ALTERNATES: &str = "info/alternates";

/// The `own` directory is first, and then those that it borrows from. A path is canonical if
/// something is there.
pub(crate) fn object_dirs(own: &Path) -> Result<Vec<PathBuf>, Error> {
    let own = own
        .canonicalize()
        .map_err(|error| file_error(own, &error))?;
    let mut found = vec![own];
    let mut searched = 0;
    // Such a directory can name more of them.
    while let Some(objects) = found.get(searched).cloned() {
        searched += 1;
        let file = objects.join(ALTERNATES);
        let content = read_if_exists(&file)?.unwrap_or_default();
        for line in content.split(|&byte| byte == b'\n') {
            if line.is_empty() || line.starts_with(b"#") {
                continue;
            }
            if line.starts_with(b"\"") {
                let why = format!("{} has a path in quotes", file.display());
                return Err(Error::refused(why));
            }
            let place = canonical(&objects.join(OsStr::from_bytes(line)));
            if !found.contains(&place) {
                found.push(place);
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests;
