//! The environment that agents and checks run with.
//!
//! A verdict must not depend on the shell that started the daemon. So the daemon loads the
//! environment once, from the user's login shell, which it starts with a fixed environment. The
//! `[env]` of a project overrides it, and each process of a task also gets the [`TASK_VARIABLES`].
//! How profiles behave is in `docs/platform-behavior.md`, section 4.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::process::Command;

use crate::Error;
use crate::system::spawn::spawn;
use crate::system::start_time::StartTime;
use crate::system::supervisor::{KILL_DEADLINE, ProcessGroup, kill_within};
use nook_protocol::paths::DATA_DIR;
use nook_protocol::project::ProjectName;
use nook_protocol::task::TaskId;

/// These differ between tasks by design, so the [`EnvHash`] leaves them out.
pub const TASK_VARIABLES: [&str; 7] = [
    "NOOK_TASK_ID",
    "NOOK_WORKTREE",
    "NOOK_PROJECT",
    "NOOK_BRANCH",
    "NOOK_DIFF",
    "NOOK_CHECK_DIR",
    "NOOK_STOPPED_CHECK_DIR",
];

/// Profiles took 10 to 47 ms in the experiments. This is a part of the [time](StartTime) of the
/// start, so the daemon can say that the shell hangs before the client gives up.
pub(crate) const LOGIN_SHELL_TIMEOUT: Duration = Duration::from_secs(5);

const FALLBACK_SHELL: &str = "/bin/sh";

/// The default of `login(1)`, so the daemon's own `PATH` does not leak through a profile that only
/// appends to it.
const LOGIN_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// They name the user, not the shell that started the daemon.
const PASSED_TO_LOGIN_SHELL: [&str; 4] = ["HOME", "USER", "LOGNAME", "SHELL"];

/// These describe the directory of the login shell.
const SHELL_DIRECTORY: [&str; 2] = ["PWD", "OLDPWD"];

const TEMPORARY: &str = "TMPDIR";

const MARKER: &[u8] = b"NOOK_ENV_BEGIN\0";

#[derive(Debug, Clone, Copy)]
pub struct TaskVariables<'a> {
    pub id: TaskId,
    pub worktree: &'a Path,
    /// The internal name, because people can change the one on the screen.
    pub project: &'a ProjectName,
    pub branch: &'a str,
    /// `None` for setup and the agent.
    pub check: Option<CheckVariables<'a>>,
}

#[derive(Debug, Clone, Copy)]
pub struct CheckVariables<'a> {
    pub diff: &'a Path,
    /// The absolute path of an empty directory outside the worktree, for the files that the check
    /// writes.
    pub dir: &'a Path,
    /// The `NOOK_CHECK_DIR` of the last run of the same check, if that run did not finish within
    /// its limit and had the same command, commit, and environment.
    pub stopped: Option<&'a Path>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Environment {
    variables: BTreeMap<OsString, OsString>,
    /// The `TMPDIR` of the task. It is apart from the others, because the [`EnvHash`] must not have
    /// it.
    temporary: Option<PathBuf>,
    /// A `TMPDIR` of the project wins.
    is_temporary_set: bool,
}

/// The SHA-256 without the [`TASK_VARIABLES`], shown as 64 lowercase hex digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EnvHash([u8; 32]);

impl fmt::Display for EnvHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl<K: Into<OsString>, V: Into<OsString>> FromIterator<(K, V)> for Environment {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        Self {
            variables: iter
                .into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
            temporary: None,
            is_temporary_set: false,
        }
    }
}

impl Environment {
    /// Uses `$SHELL`, or `/bin/sh` if that is not set. To kill a shell that hangs takes only what
    /// is left of `time`.
    pub(crate) async fn from_login_shell(time: StartTime) -> Result<Self, Error> {
        let shell = std::env::var_os("SHELL")
            .filter(|shell| !shell.is_empty())
            .map_or_else(|| PathBuf::from(FALLBACK_SHELL), PathBuf::from);
        let to_kill = time.left_after(LOGIN_SHELL_TIMEOUT);
        Self::load(&shell, LOGIN_SHELL_TIMEOUT, to_kill).await
    }

    /// Runs `shell -l -c` in `HOME`, without input or a terminal, and with only
    /// [`PASSED_TO_LOGIN_SHELL`] and a default `PATH`. Its process group is killed after `timeout`.
    pub async fn from_shell(shell: &Path, timeout: Duration) -> Result<Self, Error> {
        Self::load(shell, timeout, KILL_DEADLINE).await
    }

    async fn load(shell: &Path, timeout: Duration, to_kill: Duration) -> Result<Self, Error> {
        let failed = |reason: String, stderr: &[u8]| {
            let shell = shell.display();
            let stderr = String::from_utf8_lossy(stderr);
            Error::other(format!(
                "could not load the environment from the login shell {shell}: {reason}; fix the \
                 shell's profile so `{shell} -l -c env` succeeds quickly (stderr: {:?})",
                stderr.trim()
            ))
        };
        let mut command = Command::new(shell);
        command
            .args(["-l", "-c", r"printf 'NOOK_ENV_BEGIN\0'; env -0"])
            .env_clear()
            .env("PATH", LOGIN_PATH)
            .envs(
                PASSED_TO_LOGIN_SHELL
                    .iter()
                    .filter_map(|name| std::env::var_os(name).map(|value| (name, value))),
            )
            .current_dir(std::env::var_os("HOME").unwrap_or_else(|| "/".into()))
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let child = spawn(&mut command)
            .map_err(|error| failed(format!("it could not be started: {error}"), b""))?;
        let group = child.id().and_then(ProcessGroup::orphan);
        let Ok(output) = tokio::time::timeout(timeout, child.wait_with_output()).await else {
            if let Some(group) = group
                && let Err(error) = kill_within(vec![group], to_kill).await
            {
                tracing::warn!(%error, "could not stop the login shell");
            }
            return Err(failed(format!("it did not finish within {timeout:?}"), b""));
        };
        let output =
            output.map_err(|error| failed(format!("it could not be read: {error}"), b""))?;
        if !output.status.success() {
            return Err(failed(
                format!("it {}", crate::system::error::describe_exit(output.status)),
                &output.stderr,
            ));
        }
        let Some(start) = output
            .stdout
            .windows(MARKER.len())
            .position(|window| window == MARKER)
        else {
            return Err(failed(
                "it printed no environment".to_owned(),
                &output.stderr,
            ));
        };
        let mut environment: Self = output.stdout[start + MARKER.len()..]
            .split(|&byte| byte == 0)
            .filter_map(|entry| {
                let split = entry.iter().position(|&byte| byte == b'=')?;
                Some((
                    OsString::from_vec(entry[..split].to_vec()),
                    OsString::from_vec(entry[split + 1..].to_vec()),
                ))
            })
            .collect();
        for name in SHELL_DIRECTORY {
            environment.variables.remove(OsStr::new(name));
        }
        tracing::info!(
            shell = %shell.display(),
            variables = environment.variables.len(),
            "loaded the environment of the login shell"
        );
        Ok(environment)
    }

    /// A command that runs `nook` has to find the daemon whose data is in `dir`, whatever the
    /// profile of the login shell says. `is_named` is whether [`DATA_DIR`] named it for the daemon.
    ///
    /// Without need, the variable is not there: with it, a build for developers would take the data
    /// of an installed nook for meant.
    pub(crate) fn with_data_in(mut self, dir: &Path, is_named: bool) -> Self {
        let value = |name: &str| self.variables.get(OsStr::new(name)).map(PathBuf::from);
        let found = value(DATA_DIR).or_else(|| Some(value("HOME")?.join(".nook")));
        if is_named || found.as_deref() != Some(dir) {
            self.variables.insert(DATA_DIR.into(), dir.into());
        }
        self
    }

    /// A `TMPDIR` in the `overrides` is then that of every task.
    #[must_use]
    pub fn with_overrides(&self, overrides: &BTreeMap<String, String>) -> Self {
        let mut environment = self.clone();
        environment.variables.extend(
            overrides
                .iter()
                .map(|(key, value)| (key.into(), value.into())),
        );
        environment.is_temporary_set |= overrides.contains_key(TEMPORARY);
        environment
    }

    pub(crate) fn with_temporary(&self, dir: PathBuf) -> Self {
        Self {
            temporary: Some(dir),
            ..self.clone()
        }
    }

    pub(crate) fn without_temporary(&self) -> Self {
        Self {
            temporary: None,
            ..self.clone()
        }
    }

    /// The `TMPDIR` that nook made for the task. `None` if its processes use another one.
    pub(crate) fn temporary(&self) -> Option<&Path> {
        let own = self.temporary.as_deref();
        own.filter(|_| !self.is_temporary_set)
    }

    pub(crate) fn variables(&self) -> &BTreeMap<OsString, OsString> {
        &self.variables
    }

    #[must_use]
    pub fn hash(&self) -> EnvHash {
        let mut hasher = Sha256::new();
        // A name holds no `=` or NUL and a value no NUL, so this is unambiguous.
        for (key, value) in &self.variables {
            if TASK_VARIABLES.iter().any(|name| key == name) {
                continue;
            }
            hasher.update(key.as_bytes());
            hasher.update(b"=");
            hasher.update(value.as_bytes());
            hasher.update(b"\0");
        }
        EnvHash(hasher.finalize().into())
    }

    /// With the values that the processes of the task `id` get. Whoever decides something by a
    /// value for them, such as where an agent can write, needs these.
    ///
    /// `$NOOK_TASK_ID` and `$NOOK_PROJECT` in a value stand for those of the task, so that each
    /// task can have a database of its own. The [`hash`](Self::hash) has the value as it was
    /// written, because it must not differ between tasks.
    pub(crate) fn of_task(&self, id: TaskId, project: &ProjectName) -> Self {
        let number = id.to_string();
        let values = self.values_of(&number, project);
        Self {
            variables: values.map(|(name, value)| (name.clone(), value)).collect(),
            ..self.clone()
        }
    }

    fn values_of(
        &self,
        number: &str,
        project: &ProjectName,
    ) -> impl Iterator<Item = (&OsString, OsString)> {
        self.variables.iter().map(move |(name, value)| {
            let value = match value.to_str() {
                Some(text) => text
                    .replace("$NOOK_TASK_ID", number)
                    .replace("$NOOK_PROJECT", project.as_str())
                    .into(),
                None => value.clone(),
            };
            (name, value)
        })
    }

    /// Exactly this environment, for a command that does not belong to a task.
    pub(crate) fn apply_alone<'c>(
        &self,
        command: &'c mut std::process::Command,
    ) -> &'c mut std::process::Command {
        command.env_clear().envs(&self.variables)
    }

    /// For a command outside of any task. A value gets the number 0 where one for a task has its
    /// own, so a database that is named after it is never that of a task.
    pub(crate) fn apply_outside_tasks(
        &self,
        command: &mut std::process::Command,
        project: &ProjectName,
    ) {
        command.env_clear().envs(self.values_of("0", project));
        for name in TASK_VARIABLES {
            command.env_remove(name);
        }
    }

    /// Gives `command` exactly this environment, with the values [of the task](Self::of_task). The
    /// variables of `task` win over others of the same name, and those of [`CheckVariables`] are
    /// unset if the command is not a check.
    pub fn apply<'c>(&self, command: &'c mut Command, task: &TaskVariables<'_>) -> &'c mut Command {
        let [id, worktree, project, branch, diff, dir, stopped] = TASK_VARIABLES;
        let number = task.id.to_string();
        command
            .env_clear()
            .envs(self.values_of(&number, task.project))
            .envs(self.temporary().map(|dir| (TEMPORARY, dir)))
            .env(id, &number)
            .env(worktree, task.worktree)
            .env(project, task.project.as_str())
            .env(branch, task.branch);
        for (name, path) in [
            (diff, task.check.map(|check| check.diff)),
            (dir, task.check.map(|check| check.dir)),
            (stopped, task.check.and_then(|check| check.stopped)),
        ] {
            match path {
                Some(path) => command.env(name, path),
                None => command.env_remove(name),
            };
        }
        command
    }
}

#[cfg(test)]
mod tests;
