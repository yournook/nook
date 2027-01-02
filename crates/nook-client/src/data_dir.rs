//! Which directory has the data of nook: the one that [`DATA_DIR`] names, or else the `.nook` in
//! the home.
//!
//! Whoever develops nook may also work with an installed one. So a build that is no release does
//! not open the `.nook` of the person who runs it, unless the variable names that.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use nix::unistd::{Uid, User};
use nook_protocol::paths::{DATA_DIR, NookDir};
use nook_protocol::{Error, is_release};

/// For every program on the machine of the person.
pub fn own() -> Result<NookDir, Error> {
    let (named, home) = (std::env::var_os(DATA_DIR), std::env::home_dir());
    find(named, home, is_release(), home_of_user).map(NookDir::new)
}

/// Whether a nook that does not know [`DATA_DIR`] would use another directory.
#[must_use]
pub fn is_elsewhere(nook: &NookDir) -> bool {
    std::env::home_dir().is_none_or(|home| is_not_in(&home, nook))
}

/// Whether the nook of a person with this `home` uses another directory by itself.
pub(crate) fn is_not_in(home: &Path, nook: &NookDir) -> bool {
    !is_same(nook.root(), &in_home(home))
}

fn find(
    named: Option<OsString>,
    home: Option<PathBuf>,
    is_release: bool,
    home_of_user: impl FnOnce() -> Result<Option<PathBuf>, Error>,
) -> Result<PathBuf, Error> {
    if let Some(named) = named {
        let dir = PathBuf::from(named);
        if !dir.is_absolute() {
            return Err(Error::other(format!(
                "{DATA_DIR} must be an absolute path, not {:?}",
                dir.display().to_string()
            )));
        }
        return Ok(dir);
    }
    // A relative `HOME` would put the data under the current directory, possibly inside a
    // repository.
    let home = home.filter(|home| home.is_absolute()).ok_or_else(|| {
        Error::other("could not find the home directory; set HOME to an absolute path")
    })?;
    let dir = in_home(&home);
    if !is_release && home_of_user()?.is_some_and(|of_user| is_same(&dir, &in_home(&of_user))) {
        return Err(Error::other(format!(
            "this nook is a build for developers, which does not open {0} by itself, because your \
             installed nook may use that; set {DATA_DIR} to another directory with a short path, \
             such as /tmp/nook-dev, or to {0} if you mean it",
            dir.display()
        )));
    }
    Ok(dir)
}

fn in_home(home: &Path) -> PathBuf {
    home.join(".nook")
}

/// Also if a link leads there. Neither has to exist.
fn is_same(one: &Path, other: &Path) -> bool {
    real(one) == real(other)
}

fn real(dir: &Path) -> PathBuf {
    let in_real_parent = || Some(dir.parent()?.canonicalize().ok()?.join(dir.file_name()?));
    { dir.canonicalize().ok().or_else(in_real_parent) }.unwrap_or_else(|| dir.to_owned())
}

/// Not from `HOME`, which can be another directory for a try. `None` if the system does not know
/// the user, as in some containers.
fn home_of_user() -> Result<Option<PathBuf>, Error> {
    let user = User::from_uid(Uid::current());
    let user =
        user.map_err(|error| Error::failed("could not look up your home directory", error))?;
    Ok(user.map(|user| user.dir))
}

#[cfg(test)]
mod tests;
