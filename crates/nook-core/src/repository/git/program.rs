//! Which program Nook starts as its own Git.
//!
//! On a Mac, `/usr/bin/git` only looks for the Git of the developer tools and starts that, which
//! takes three times as long as Git itself. So Nook starts that one if it would get the other. It
//! looks each time, which is only a few system calls, because the tools can be updated, removed, or
//! switched, and another Git can be installed.

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::system::paths::is_there;

pub(super) const GIT: &str = "git";

/// What `xcode-select --switch` writes. There is none before.
const CHOSEN: &str = "/var/db/xcode_select_link";

/// Where the tools are if nobody has chosen any. The first one that is there counts.
const USUAL: [&str; 2] = [
    "/Applications/Xcode.app/Contents/Developer",
    "/Library/Developer/CommandLineTools",
];

/// The Git that nook runs for itself, or only its name to look for it in the `PATH`.
pub(super) fn of_nook() -> PathBuf {
    env::var_os("PATH")
        .filter(|_| cfg!(target_os = "macos"))
        .and_then(|path| behind_apples(&path))
        .unwrap_or_else(|| GIT.into())
}

fn behind_apples(path: &OsStr) -> Option<PathBuf> {
    let mut all = env::split_paths(path).map(|dir| dir.join(GIT));
    let first = all.find_map(|git| match is_there(&git) {
        Ok(false) => None,
        Ok(true) => Some(Some(git)),
        Err(_) => Some(None),
    });
    if first?? != Path::new("/usr/bin/git") {
        return None;
    }
    let chosen = env::var_os("DEVELOPER_DIR");
    of_tools(chosen, Path::new(CHOSEN), &USUAL.map(Path::new))
}

/// `None` if it is not certain that the tools have a Git. Then `/usr/bin/git` finds it or says what
/// is wrong. The tools are those in `chosen`, or else where `link` leads, or else the first of the
/// `usual` ones.
fn of_tools(chosen: Option<OsString>, link: &Path, usual: &[&Path]) -> Option<PathBuf> {
    let tools = match (chosen, fs::read_link(link)) {
        (Some(chosen), _) => chosen.into(),
        (None, Ok(tools)) => tools,
        (None, Err(error)) if error.kind() == ErrorKind::NotFound => {
            let first = usual.iter().find(|tools| is_there(tools).unwrap_or(true));
            first?.to_path_buf()
        }
        (None, Err(_)) => return None,
    };
    let git = tools.join("usr/bin/git");
    (git.is_absolute() && git.is_file()).then_some(git)
}

#[cfg(test)]
mod tests;
