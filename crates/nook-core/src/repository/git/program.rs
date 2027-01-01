#[cfg(not(target_os = "linux"))]
use std::env;
use std::path::PathBuf;

#[cfg(not(target_os = "linux"))]
mod macos;

pub(super) const GIT: &str = "git";

/// Only the name `git` if it is to be looked for in the `PATH`.
pub(super) fn of_nook() -> PathBuf {
    #[cfg(not(target_os = "linux"))]
    if let Some(git) = env::var_os("PATH").and_then(|path| macos::behind_apples(&path)) {
        return git;
    }
    GIT.into()
}
