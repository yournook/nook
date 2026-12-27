//! The programs of the system, for a test that must not find those of the developer.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use crate::process::output;
use crate::shared::once;

const SYSTEM: &str = "/usr/bin:/bin";

/// The `PATH` with only the programs of the system.
///
/// On a Mac, `/usr/bin/git` only looks for the Git of the developer tools and starts that, which
/// takes three times as long as Git itself. So the directory of that Git comes first there.
///
/// # Panics
///
/// Panics if what an earlier test found cannot be read.
#[track_caller]
pub fn system_path() -> &'static str {
    static PATH: OnceLock<String> = OnceLock::new();
    PATH.get_or_init(|| {
        // To ask takes as long as what it saves for one Git, and many tests start only a few.
        let tools = chosen_tools(
            Path::new("/var/db/xcode_select_link"),
            std::env::var_os("DEVELOPER_DIR"),
        );
        let found = once(&format!("system-path-{tools}"), |new| {
            let path = path_with_git_of(Path::new("/usr/bin/xcrun"));
            fs::write(new.join("path"), path).expect("the path should be written");
        });
        fs::read_to_string(found.join("path")).expect("the path should be read")
    })
}

/// A name for the developer tools that are chosen now, by `link` for the whole Mac or by `directory`
/// for this process. After somebody chooses others, `xcrun` has another answer.
fn chosen_tools(link: &Path, directory: Option<OsString>) -> String {
    let directory = directory.map(PathBuf::from);
    let tools = directory.or_else(|| fs::read_link(link).ok());
    let tools = tools.unwrap_or_default();
    let name = tools.to_string_lossy();
    name.replace(|it: char| !it.is_ascii_alphanumeric(), "_")
}

/// [`SYSTEM`], after the directory of the Git that `xcrun` names. Without an answer, as on Linux,
/// there is only one Git, and `SYSTEM` has it.
fn path_with_git_of(xcrun: &Path) -> String {
    let mut asks = Command::new(xcrun);
    asks.args(["--find", "git"]).stdin(Stdio::null());
    let answer = output(&mut asks).ok().filter(|it| it.status.success());
    let git = answer.and_then(|it| String::from_utf8(it.stdout).ok());
    match git.as_deref().and_then(|it| it.trim().strip_suffix("/git")) {
        Some(directory) => format!("{directory}:{SYSTEM}"),
        None => SYSTEM.to_owned(),
    }
}

#[cfg(test)]
mod tests;
