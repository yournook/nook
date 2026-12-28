//! The oldest Git that Nook works with.
//!
//! Of what Nook needs, Git got the attributes from a commit (`GIT_ATTR_SOURCE`) last, in 2.41, and
//! an older one ignores that without a word. The limit is a little above it, at the Git of Ubuntu
//! 24.04, because CI can run the tests with that one, and few people have one in between.
//!
//! A Git that is too old is refused where a person asks for something, and never when the daemon
//! starts or when it goes on by itself.

use std::env;
use std::ffi::OsStr;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use super::program::{Known, Program};
use super::{Git, Hooks};
use crate::Error;
use crate::environment::Environment;

/// The job "Oldest Git" in `.github/workflows/ci.yml` and `docs/install.md` name it too.
const OLDEST: (u32, u32) = (2, 43);

/// Fails if the Git in `environment`, that of the tasks, or else that of nook itself, is too old
/// for Nook.
///
/// # Errors
///
/// Also fails if there is no Git.
pub(crate) fn ensure_new_enough(environment: Option<&Environment>) -> Result<(), Error> {
    static KNOWN: Mutex<Known> = Mutex::new(Known::new());
    let path = match environment {
        Some(environment) => environment.variables().get(OsStr::new("PATH")).cloned(),
        None => env::var_os("PATH"),
    };
    let program = path.and_then(|path| Program::find(&path));
    let ask = || {
        let git = Git::new(Hooks::Off, environment, Path::new("/"));
        git.args(["version"]).text()
    };
    let Some(version) = find_too_old(&KNOWN, program, ask)? else {
        return Ok(());
    };
    let (major, minor) = OLDEST;
    let what_to_do = if environment.is_some() {
        "it is the one that the tasks find, in the PATH of your login shell or in that under [env] \
         in a nook.toml; put a newer one there, and run `nook daemon stop` once no task is active, \
         because the daemon asks the login shell only when it starts"
    } else {
        "install a newer one, and if `git --version` shows that already, run `nook daemon stop` \
         once no task is active, because the daemon keeps the PATH that it started with"
    };
    Err(Error::other(format!(
        "Git {version} is too old for Nook, which needs {major}.{minor} or later; {what_to_do}"
    )))
}

/// The version of Git if it is too old. `ask` gives the output of `git version`, and is not called if
/// `program`, the file that it would start, is among the `known` ones. `program` was looked at
/// before, so if another one takes its place meanwhile, that one is not known. An old one is never
/// remembered, and neither is a failure.
fn find_too_old(
    known: &Mutex<Known>,
    program: Option<Program>,
    ask: impl FnOnce() -> Result<String, Error>,
) -> Result<Option<String>, Error> {
    let known = || known.lock().unwrap_or_else(PoisonError::into_inner);
    if program.as_ref().is_some_and(|program| known().has(program)) {
        return Ok(None);
    }
    let said = ask()?;
    let version = too_old(&said).map(str::to_owned);
    if version.is_none()
        && let Some(program) = program
    {
        known().add(program);
    }
    Ok(version)
}

/// The version in `said`, the output of `git version`, if it is older than [`OLDEST`]. One that
/// Nook cannot read is not taken for old.
fn too_old(said: &str) -> Option<&str> {
    let version = said.trim().strip_prefix("git version ")?;
    let mut numbers = version.split('.').map(str::parse);
    let (Ok(major), Ok(minor)) = (numbers.next()?, numbers.next()?) else {
        return None;
    };
    ((major, minor) < OLDEST).then_some(version)
}

#[cfg(test)]
mod tests;
