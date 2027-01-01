use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::process::output;

pub(crate) const IDENTITY_NAME: &str = "nook Test";
pub(crate) const IDENTITY_EMAIL: &str = "test@example.com";
/// That is 2026-01-01T00:00:00Z.
pub(crate) const FIXED_DATE: &str = "@1767225600 +0000";

/// Isolates a Git command from the developer's setup, so the same steps give the same commit hashes
/// on every machine.
pub fn isolate_git(command: &mut Command) -> &mut Command {
    for (name, _) in std::env::vars_os() {
        if name.as_bytes().starts_with(b"GIT_") {
            command.env_remove(name);
        }
    }
    command
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", IDENTITY_NAME)
        .env("GIT_AUTHOR_EMAIL", IDENTITY_EMAIL)
        .env("GIT_COMMITTER_NAME", IDENTITY_NAME)
        .env("GIT_COMMITTER_EMAIL", IDENTITY_EMAIL)
        .env("GIT_AUTHOR_DATE", FIXED_DATE)
        .env("GIT_COMMITTER_DATE", FIXED_DATE)
        .env("LC_ALL", "C")
}

/// Returns the trimmed standard output.
#[track_caller]
pub fn git(dir: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    isolate_git(&mut command).arg("-C").arg(dir);
    // Else git starts another process after a commit, to see if there is something to pack.
    command.args(["-c", "maintenance.auto=false"]).args(args);
    let output = output(command.stdin(Stdio::null())).expect("git should run");
    assert!(
        output.status.success(),
        "git {args:?} failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// Git would pack the repository in a process of its own, which can go on in the home once the
/// command is over.
#[track_caller]
pub(crate) fn without_maintenance(dir: &Path) {
    for (name, value) in [
        ("maintenance.auto", "false"),
        ("gc.auto", "0"),
        ("receive.autogc", "false"),
    ] {
        git(dir, &["config", name, value]);
    }
}

/// The main one first.
#[track_caller]
pub fn worktree_paths(repo: &Path) -> Vec<PathBuf> {
    git(repo, &["worktree", "list", "--porcelain"])
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(|path| Path::new(path).canonicalize().unwrap())
        .collect()
}
