//! Running git as a subprocess.

use std::io::Read as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use crate::Error;
use crate::spawn;

/// Variables that would make git use a repository other than the one `-C`
/// points to, when inherited from the environment.
const GIT_LOCATION_VARS: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
];

/// Options with which `git diff-tree` prints a patch that does not depend on the
/// settings of the user or the repository. A renamed file is a deleted and an
/// added one.
pub(crate) const PATCH_OPTIONS: [&str; 6] = [
    "-r",
    "--patch",
    "--no-renames",
    "--no-ext-diff",
    "--no-textconv",
    "--ignore-submodules=none",
];

/// Runs git in `repo` and returns its output whatever its exit status.
///
/// Git's messages are kept untranslated so that callers can recognize them
/// and so that the details nook reports are in one language.
///
/// # Errors
///
/// Fails only if git cannot be started.
pub(crate) fn run(repo: &Path, args: &[&str]) -> Result<Output, Error> {
    let mut command = command(repo);
    command.args(args);
    start(args, command)
}

/// Git in `dir`, without its arguments.
pub(crate) fn command(dir: &Path) -> Command {
    let mut command = Command::new("git");
    set_up(&mut command, dir);
    command
}

/// Makes `command`, which is git without its arguments, run in `dir`. Its environment
/// has to be complete by then.
///
/// No hook runs, because the agent may have written it. Git has hooks for most of what it
/// does, `post-index-change` even for `git status`.
pub(crate) fn set_up(command: &mut Command, dir: &Path) {
    set_up_with_hooks(command, dir);
    command.args(["-c", "core.hooksPath=/dev/null"]);
}

/// Like [`set_up`], but the hooks of the user run. A push needs them, for example for Git
/// LFS, and a new worktree gets what `git worktree add` would give it by hand.
pub(crate) fn set_up_with_hooks(command: &mut Command, dir: &Path) {
    for var in GIT_LOCATION_VARS {
        command.env_remove(var);
    }
    command
        .env("LC_ALL", "C")
        // Objects are what their hash says, whatever `refs/replace` and
        // `info/grafts` put in their place.
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_GRAFT_FILE", "/dev/null")
        .arg("-C")
        .arg(dir)
        // Said about each graft file, and it would be the reason of every failure.
        .args(["-c", "advice.graftFileDeprecated=false"])
        // A cache of the parents of each commit, which the agent can write.
        .args(["-c", "core.commitGraph=false"])
        // A program from the configuration of the repository, which would run
        // outside the process group of any task.
        .args(["-c", "core.fsmonitor=false"]);
}

fn start(args: &[&str], mut command: Command) -> Result<Output, Error> {
    spawn::output(&mut command).map_err(|error| Error::git(&args.join(" "), error))
}

/// Runs git in `repo`. Returns `None` when git exits with status 1, which the
/// commands used here reserve for "not found".
pub(crate) fn git(repo: &Path, args: &[&str]) -> Result<Option<Vec<u8>>, Error> {
    let mut command = command(repo);
    command.args(args);
    found(args, command)
}

/// Runs `command`, which is git with `args`, with the result of [`git`].
pub(crate) fn found(args: &[&str], command: Command) -> Result<Option<Vec<u8>>, Error> {
    let output = start(args, command)?;
    if output.status.success() {
        Ok(Some(output.stdout))
    } else if output.status.code() == Some(1) {
        Ok(None)
    } else {
        Err(failure(args, &output.stderr))
    }
}

/// Like [`git`], but returns the trimmed output and treats empty output as "not found".
pub(crate) fn git_line(repo: &Path, args: &[&str]) -> Result<Option<String>, Error> {
    Ok(git(repo, args)?
        .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned())
        .filter(|line| !line.is_empty()))
}

/// Runs git in `dir` and returns its standard output.
pub(crate) fn run_git(dir: &Path, args: &[&str]) -> Result<String, Error> {
    let mut command = command(dir);
    command.args(args);
    output_of(args, command)
}

/// Runs `command`, which is git with `args`, with the result of [`run_git`].
pub(crate) fn output_of(args: &[&str], command: Command) -> Result<String, Error> {
    bytes_of(args, command).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// Like [`output_of`], but keeps output that is not UTF-8 as it is.
pub(crate) fn bytes_of(args: &[&str], command: Command) -> Result<Vec<u8>, Error> {
    let output = start(args, command)?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(failure(args, &output.stderr))
    }
}

/// Like [`bytes_of`], but reads at most `limit` bytes of the output. Git is
/// stopped if it has more.
pub(crate) fn bytes_up_to(
    limit: usize,
    args: &[&str],
    mut command: Command,
) -> Result<Vec<u8>, Error> {
    let io_error = |error: std::io::Error| Error::git(&args.join(" "), error);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = spawn::spawn_blocking(&mut command).map_err(io_error)?;
    let mut bytes = Vec::new();
    let read = match child.stdout.take() {
        // The pipe is closed afterwards, which ends a git that has more.
        Some(stdout) => stdout.take(limit as u64).read_to_end(&mut bytes),
        None => Ok(0),
    };
    let output = child.wait_with_output().map_err(io_error)?;
    read.map_err(io_error)?;
    if output.status.success() || bytes.len() == limit {
        Ok(bytes)
    } else {
        Err(failure(args, &output.stderr))
    }
}

pub(crate) fn failure(args: &[&str], stderr: &[u8]) -> Error {
    Error::git(&args.join(" "), String::from_utf8_lossy(stderr).trim())
}

/// The path in a record of `git status --porcelain -z`, if it is untracked.
pub(crate) fn untracked_path(record: &str) -> Option<&Path> {
    record.strip_prefix("?? ").map(Path::new)
}

/// `text` in which no URL has a user and a password, which must not be shown.
pub(crate) fn without_logins(text: &str) -> String {
    let mut parts = text.split("://");
    let mut shown = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let is_end = |char: char| char.is_whitespace() || "/?#".contains(char);
        let (host, rest) = part.split_at(part.find(is_end).unwrap_or(part.len()));
        let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
        shown.extend(["://", host, rest]);
    }
    shown
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::process::Command;

    use nook_test_support::{TempHome, TestRepo, write_executable};

    use super::{GIT_LOCATION_VARS, run_git, set_up};
    use crate::environment::Environment;

    #[test]
    fn a_failure_says_only_what_went_wrong() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("file", "x\n").commit("a commit");

        let failed = run_git(repo.path(), &["merge-base", "HEAD", "nonsense"]);

        assert_eq!(
            failed.unwrap_err().to_string(),
            "git merge-base HEAD nonsense failed: fatal: Not a valid object name nonsense"
        );
    }

    /// The agent can write the commit graph, a cache in which Git looks up the parents of
    /// a commit.
    #[test]
    fn commits_are_counted_without_the_cache() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let commit = |content: &str| repo.write("file", content).commit(content);
        let commits = [commit("base"), commit("hidden"), commit("shown")];
        repo.git(&["commit-graph", "write", "--reachable"]);
        let cache = repo.path().join(".git/objects/info/commit-graph");
        let mut bytes = fs::read(&cache).unwrap();
        // The commits are in the order of their hashes. Each has the hash of its tree and
        // then the position of its first parent.
        let mut sorted = commits.clone();
        sorted.sort();
        let position = |commit: &String| sorted.iter().position(|other| other == commit).unwrap();
        let chunks = usize::from(bytes[6]);
        let data = (0..chunks)
            .map(|chunk| &bytes[8 + 12 * chunk..][..12])
            .find(|entry| entry.starts_with(b"CDAT"))
            .map(|entry| u64::from_be_bytes(entry[4..].try_into().unwrap()))
            .unwrap();
        let parent = usize::try_from(data).unwrap() + 36 * position(&commits[2]) + 20;
        let base = u32::try_from(position(&commits[0])).unwrap();
        bytes[parent..parent + 4].copy_from_slice(&base.to_be_bytes());
        fs::remove_file(&cache).unwrap();
        fs::write(&cache, bytes).unwrap();
        let count = ["rev-list", "--count", &commits[2], "--not", &commits[0]];
        assert_eq!(repo.git(&count), "1", "the cache is used");

        assert_eq!(run_git(repo.path(), &count).unwrap(), "2\n");
    }

    /// The agent can write the file, which names other parents for a commit.
    #[test]
    fn commits_are_counted_without_grafts() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let commit = |content: &str| repo.write("file", content).commit(content);
        let [base, _, shown] = [commit("base"), commit("hidden"), commit("shown")];
        repo.write(".git/info/grafts", format!("{shown} {base}\n"));
        let count = ["rev-list", "--count", &shown, "--not", &base];
        assert_eq!(repo.git(&count), "1", "the grafts are used");

        assert_eq!(run_git(repo.path(), &count).unwrap(), "2\n");
    }

    #[test]
    fn no_program_of_the_repository_watches_the_files() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("file", "x\n").commit("a commit");
        let (program, ran) = (home.path().join("watch"), home.path().join("ran"));
        write_executable(&program, &format!("#!/bin/sh\ntouch '{}'\n", ran.display()));
        repo.git(&["config", "core.fsmonitor", program.to_str().unwrap()]);

        run_git(repo.path(), &["status"]).unwrap();

        assert!(!ran.exists());
        repo.git(&["status"]);
        assert!(ran.exists(), "git alone runs it");
    }

    #[test]
    fn the_environment_cannot_name_another_repository() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("file", "x\n").commit("a commit");
        let environment: Environment = GIT_LOCATION_VARS
            .map(|name| (name, "/nonexistent".to_owned()))
            .into_iter()
            .chain([("PATH", std::env::var("PATH").unwrap())])
            .collect();
        let mut git = Command::new("git");
        environment.apply_alone(&mut git);
        set_up(&mut git, repo.path());

        let status = git.args(["status", "--porcelain"]).output().unwrap();

        assert_eq!(String::from_utf8_lossy(&status.stderr), "");
        assert!(status.status.success());
        assert!(status.stdout.is_empty(), "{status:?}");
    }
}
