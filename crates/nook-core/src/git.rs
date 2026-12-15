//! Running git as a subprocess.

use std::path::Path;
use std::process::{Command, Output};

use crate::Error;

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

/// Runs git in `repo` and returns its output whatever its exit status.
///
/// Git's messages are kept untranslated so that callers can recognize them
/// and so that the details nook reports are in one language.
///
/// # Errors
///
/// Returns [`Error::Git`] only if git cannot be started.
pub(crate) fn run(repo: &Path, args: &[&str]) -> Result<Output, Error> {
    let mut command = Command::new("git");
    for var in GIT_LOCATION_VARS {
        command.env_remove(var);
    }
    command
        .env("LC_ALL", "C")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|error| Error::Git {
            command: args.join(" "),
            detail: error.to_string(),
        })
}

/// Runs git in `repo`. Returns `None` when git exits with status 1, which the
/// commands used here reserve for "not found".
pub(crate) fn git(repo: &Path, args: &[&str]) -> Result<Option<Vec<u8>>, Error> {
    let output = run(repo, args)?;
    if output.status.success() {
        Ok(Some(output.stdout))
    } else if output.status.code() == Some(1) {
        Ok(None)
    } else {
        Err(Error::Git {
            command: args.join(" "),
            detail: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        })
    }
}

/// Like [`git`], but returns the trimmed output and treats empty output as "not found".
pub(crate) fn git_line(repo: &Path, args: &[&str]) -> Result<Option<String>, Error> {
    Ok(git(repo, args)?
        .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned())
        .filter(|line| !line.is_empty()))
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::path::Path;
    use std::process::Command;

    use super::GIT_LOCATION_VARS;

    /// Runs git in `dir` isolated from the user's configuration, panics if it
    /// fails, and returns its trimmed standard output.
    pub(crate) fn git(dir: &Path, args: &[&str]) -> String {
        let mut command = Command::new("git");
        for var in GIT_LOCATION_VARS {
            command.env_remove(var);
        }
        let output = command
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .expect("git should run");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }
}
