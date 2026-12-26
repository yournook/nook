//! The environment that agents and checks run with.
//!
//! A verdict must not depend on the shell that happened to start the daemon.
//! So the daemon loads the environment once, at start, from the user's login
//! shell, which it starts with a fixed environment of its own. A project's
//! `[env]` table overrides that environment, and each process of a task also
//! gets the task variables ([`TASK_VARIABLES`]).
//!
//! The facts behind the loading come from `docs/platform-behavior.md`,
//! section 4: text that a profile prints comes before the marker and is
//! skipped, a profile that reads its input gets EOF at once, and a profile
//! that hangs is stopped by a timeout that kills the shell's process group.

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
use crate::project::ProjectName;
use crate::spawn::spawn;
use crate::start_time::StartTime;
use crate::supervisor::{KILL_DEADLINE, ProcessGroup, kill_within};
use crate::task::TaskId;

/// The variables that differ between tasks by design, so they are left out
/// of the [`EnvHash`].
pub const TASK_VARIABLES: [&str; 7] = [
    "NOOK_TASK_ID",
    "NOOK_WORKTREE",
    "NOOK_PROJECT",
    "NOOK_BRANCH",
    "NOOK_DIFF",
    "NOOK_CHECK_DIR",
    "NOOK_STOPPED_CHECK_DIR",
];

/// How long the login shell may take. Profiles took 10 to 47 ms in the
/// experiments. It is a part of the [time](StartTime) of the start, so the daemon can
/// say that the shell hangs before the client gives up.
pub(crate) const LOGIN_SHELL_TIMEOUT: Duration = Duration::from_secs(5);

/// The shell used when `SHELL` is not set.
const FALLBACK_SHELL: &str = "/bin/sh";

/// What the login shell starts with besides the variables it is given:
/// the default search path of `login(1)`, so the daemon's own `PATH` does not
/// leak through a profile that only appends to it.
const LOGIN_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// The variables passed from the daemon to the login shell. They name the
/// user, not the shell that started the daemon.
const PASSED_TO_LOGIN_SHELL: [&str; 4] = ["HOME", "USER", "LOGNAME", "SHELL"];

/// The variables that describe the login shell's own directory, not the
/// directory an agent or a check runs in.
const SHELL_DIRECTORY: [&str; 2] = ["PWD", "OLDPWD"];

/// The variable with the directory for temporary files.
const TEMPORARY: &str = "TMPDIR";

/// Printed before the environment, so text that a profile prints is skipped.
const MARKER: &[u8] = b"NOOK_ENV_BEGIN\0";

/// The variables of a task, set in every process of the task.
#[derive(Debug, Clone, Copy)]
pub struct TaskVariables<'a> {
    /// `NOOK_TASK_ID`. `None` for a [trial](crate::trial), which gets the number 0. No task
    /// has that one, so a database that is named after it is never that of a task.
    pub id: Option<TaskId>,
    /// `NOOK_WORKTREE`.
    pub worktree: &'a Path,
    /// `NOOK_PROJECT`. This is the internal name of the project, not the name
    /// shown on the screen, which people can change.
    pub project: &'a ProjectName,
    /// `NOOK_BRANCH`.
    pub branch: &'a str,
    /// What only a check gets. `None` for setup and the agent.
    pub check: Option<CheckVariables<'a>>,
}

/// The variables that only a check gets.
#[derive(Debug, Clone, Copy)]
pub struct CheckVariables<'a> {
    /// `NOOK_DIFF`, the absolute path of the task's diff.
    pub diff: &'a Path,
    /// `NOOK_CHECK_DIR`, the absolute path of an empty directory outside the
    /// worktree, for the files that the check writes.
    pub dir: &'a Path,
    /// `NOOK_STOPPED_CHECK_DIR`, the `NOOK_CHECK_DIR` of the last run of the same
    /// check, if that run did not finish within its limit and ran the same command on
    /// the same commit in the same environment. Unset otherwise.
    pub stopped: Option<&'a Path>,
}

/// A set of environment variables, sorted by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Environment {
    variables: BTreeMap<OsString, OsString>,
    /// The `TMPDIR` of the task that the environment is for. It is apart from the others,
    /// because it differs between tasks by design, so the [`EnvHash`] must not have it.
    temporary: Option<PathBuf>,
    /// Whether the project has set `TMPDIR` itself, which wins.
    is_temporary_set: bool,
}

/// The SHA-256 of an [`Environment`] without its [`TASK_VARIABLES`]. It is
/// shown as 64 lowercase hex digits.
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
    /// Loads the environment of the user's login shell: `$SHELL`, or
    /// `/bin/sh` when `SHELL` is not set, as read from the daemon's own
    /// environment. To kill a shell that hangs takes only what is left of `time`.
    ///
    /// # Errors
    ///
    /// The errors of [`Environment::from_shell`].
    pub(crate) async fn from_login_shell(time: StartTime) -> Result<Self, Error> {
        let shell = std::env::var_os("SHELL")
            .filter(|shell| !shell.is_empty())
            .map_or_else(|| PathBuf::from(FALLBACK_SHELL), PathBuf::from);
        let to_kill = time.left_after(LOGIN_SHELL_TIMEOUT);
        Self::load(&shell, LOGIN_SHELL_TIMEOUT, to_kill).await
    }

    /// Runs `shell -l -c` with stdin closed, no terminal, and a fixed
    /// environment ([`PASSED_TO_LOGIN_SHELL`] from the daemon, and a default
    /// `PATH`), in `HOME`, and reads the environment it prints. The shell
    /// leads its own process group, which is killed if it takes longer than
    /// `timeout`.
    ///
    /// # Errors
    ///
    /// Fails if the shell cannot be started, exits with a failure, prints no environment,
    /// or does not finish in time.
    pub async fn from_shell(shell: &Path, timeout: Duration) -> Result<Self, Error> {
        Self::load(shell, timeout, KILL_DEADLINE).await
    }

    /// Does what [`from_shell`](Self::from_shell) says. The processes of a shell that takes longer
    /// have the time `to_kill` to be gone after SIGKILL.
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
                format!("it {}", crate::error::describe_exit(output.status)),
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

    /// This environment with `overrides`, a project's `[env]` table, added
    /// or replacing what is there. A `TMPDIR` in it is then that of every task.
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

    /// This environment for one task, whose directory for temporary files is `dir`, unless the
    /// project has set another one.
    pub(crate) fn with_temporary(&self, dir: PathBuf) -> Self {
        Self {
            temporary: Some(dir),
            ..self.clone()
        }
    }

    /// This environment with the `TMPDIR` of the project, whichever task it was for.
    pub(crate) fn without_temporary(&self) -> Self {
        Self {
            temporary: None,
            ..self.clone()
        }
    }

    /// The directory for temporary files that Nook made for the task, if it is the one that its
    /// processes use.
    pub(crate) fn temporary(&self) -> Option<&Path> {
        let own = self.temporary.as_deref();
        own.filter(|_| !self.is_temporary_set)
    }

    /// All variables, by name, without the `TMPDIR` that [`temporary`](Self::temporary) names.
    pub(crate) fn variables(&self) -> &BTreeMap<OsString, OsString> {
        &self.variables
    }

    /// The hash of this environment without its [`TASK_VARIABLES`].
    #[must_use]
    pub fn hash(&self) -> EnvHash {
        let mut hasher = Sha256::new();
        // A name holds no `=` or NUL and a value no NUL, so the encoding is
        // unambiguous.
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

    /// This environment with the values that the processes of the task `id` of `project` get. Whoever
    /// decides something by a value for them, such as where an agent can write, needs these.
    ///
    /// `$NOOK_TASK_ID` and `$NOOK_PROJECT` in a value stand for those of the task, so that
    /// `[env]` can give each task a database of its own. The [`hash`](Self::hash) has the
    /// value as it was written, because it must not differ between tasks.
    pub(crate) fn of_task(&self, id: TaskId, project: &ProjectName) -> Self {
        let number = number(Some(id));
        let values = self.values_of(&number, project);
        Self {
            variables: values.map(|(name, value)| (name.clone(), value)).collect(),
            ..self.clone()
        }
    }

    /// Each variable with its value for the task with this `number` in `project`.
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

    /// Makes `command`, which does not belong to the run of a task, run with exactly
    /// this environment.
    pub(crate) fn apply_alone<'c>(
        &self,
        command: &'c mut std::process::Command,
    ) -> &'c mut std::process::Command {
        command.env_clear().envs(&self.variables)
    }

    /// Makes `command` run with exactly this environment and the variables of
    /// `task`, which win over a variable of the same name. Those of
    /// [`CheckVariables`] are unset if the command is not a check.
    ///
    /// The values are those [of the task](Self::of_task).
    pub fn apply<'c>(&self, command: &'c mut Command, task: &TaskVariables<'_>) -> &'c mut Command {
        let [id, worktree, project, branch, diff, dir, stopped] = TASK_VARIABLES;
        let number = number(task.id);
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

/// The value of `NOOK_TASK_ID` for the task `id`, see [`TaskVariables::id`].
fn number(id: Option<TaskId>) -> String {
    id.map_or_else(|| "0".to_owned(), |id| id.to_string())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use tokio::process::Command;

    use super::{Environment, TASK_VARIABLES, TaskVariables};

    fn base() -> Environment {
        [
            ("HOME", "/home/me"),
            ("PATH", "/usr/bin:/bin"),
            ("LANG", "C"),
        ]
        .into_iter()
        .collect()
    }

    fn overrides(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn the_same_environment_gives_the_same_hash() {
        assert_eq!(base().hash(), base().hash());
        let reversed: Environment = [
            ("LANG", "C"),
            ("PATH", "/usr/bin:/bin"),
            ("HOME", "/home/me"),
        ]
        .into_iter()
        .collect();
        assert_eq!(reversed.hash(), base().hash());
        assert_eq!(base().hash().to_string().len(), 64);
    }

    #[test]
    fn changing_adding_or_removing_a_variable_changes_the_hash() {
        let changed = base().with_overrides(&overrides(&[("LANG", "en_US.UTF-8")]));
        let added = base().with_overrides(&overrides(&[("EXTRA", "")]));
        let removed: Environment = [("HOME", "/home/me"), ("PATH", "/usr/bin:/bin")]
            .into_iter()
            .collect();
        for other in [changed, added, removed] {
            assert_ne!(other.hash(), base().hash(), "{other:?}");
        }
        // Moving text between a name and its value is a change too.
        let a: Environment = [("AB", "C")].into_iter().collect();
        let b: Environment = [("A", "BC")].into_iter().collect();
        assert_ne!(a.hash(), b.hash());
    }

    #[test]
    fn task_variables_do_not_affect_the_hash() {
        let with_task = base().with_overrides(&overrides(&TASK_VARIABLES.map(|name| (name, "x"))));
        assert_eq!(with_task.hash(), base().hash());
    }

    #[test]
    fn the_temporary_directory_of_a_task_is_its_tmpdir_unless_the_project_sets_one() {
        let project = "app".parse().unwrap();
        let task = TaskVariables {
            id: None,
            worktree: Path::new("/w"),
            project: &project,
            branch: "b",
            check: None,
        };
        let tmpdir = |environment: &Environment| {
            let mut command = Command::new("true");
            environment.apply(&mut command, &task);
            let set = command.as_std().get_envs();
            let mut set = set.filter(|(name, _)| *name == "TMPDIR");
            set.next().and_then(|(_, value)| Some(value?.to_owned()))
        };
        let variables = [("LANG", "C"), ("TMPDIR", "/shared")];
        let login: Environment = variables.into_iter().collect();
        assert_eq!(tmpdir(&login), Some("/shared".into()));

        let own = login.with_temporary("/n/tmp/app/7".into());
        assert_eq!(tmpdir(&own), Some("/n/tmp/app/7".into()));
        assert_eq!(own.hash(), login.hash());
        let with_other = own.with_overrides(&overrides(&[("LANG", "C")]));
        assert_eq!(tmpdir(&with_other), Some("/n/tmp/app/7".into()));
        // Also if something else is added after the settings of the project.
        let by_project = login.with_overrides(&overrides(&[("TMPDIR", "/ram")]));
        let by_project = by_project.with_overrides(&overrides(&[("LANG", "C")]));
        let by_project = by_project.with_temporary("/n/tmp/app/7".into());
        assert_eq!(tmpdir(&by_project), Some("/ram".into()));
    }

    #[test]
    fn an_override_replaces_or_adds_a_variable() {
        let environment = base().with_overrides(&overrides(&[
            ("PATH", "/opt/bin"),
            ("RUSTC_WRAPPER", "sccache"),
        ]));
        let expected: Environment = [
            ("HOME", "/home/me"),
            ("PATH", "/opt/bin"),
            ("LANG", "C"),
            ("RUSTC_WRAPPER", "sccache"),
        ]
        .into_iter()
        .collect();
        assert_eq!(environment, expected);
    }
}
