//! A program that does not know the variable of the home would work with the login of the user, and
//! a sign-in would replace that login. So it is asked for its version first, each time, because a
//! person can install another one at any time. No answer is a refusal, too.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use nook_agent::{CheckVersion, Kind, Login};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::time::timeout;

use super::sign_in::not_started;
use super::{AccountKey, InUse, is_program_of};
use crate::Error;
use crate::system::environment::Environment;
use crate::system::error::{describe, describe_exit};
use crate::system::spawn::spawn;
use crate::system::supervisor::{KillOnDrop, ProcessGroup};

const LIMIT: Duration = Duration::from_secs(30);

const READ_LIMIT: Duration = Duration::from_secs(5);

const PRINTED_LIMIT: u64 = 1024;

pub(super) const VERSION: &[&str] = &["--version"];

impl InUse {
    /// Fails, with why for the user, if the agent can work with another login than that of this
    /// account.
    pub(crate) async fn check(
        &self,
        command: &str,
        args: &[String],
        environment: &Environment,
        dir: &Path,
    ) -> Result<(), Error> {
        let (AccountKey { kind, .. }, _) = self.own;
        let (Some(used), Some(home), Some(login)) = (&self.used, &self.home, kind.login()) else {
            return Ok(());
        };
        let refused = |why: String| {
            let name = used.name.as_str();
            Error::other(format!("the agent cannot use the account {name:?}: {why}"))
        };
        (login.check_args)(args).map_err(refused)?;
        check_file(login, &home.own).map_err(refused)?;
        // Nobody knows what a script does.
        let Some(check) = login.check_version.filter(|_| is_program_of(kind, command)) else {
            return Ok(());
        };
        let mut asked = std::process::Command::new(command);
        environment
            .with_overrides(&self.variables)
            .apply_alone(&mut asked)
            .args(VERSION)
            .current_dir(dir);
        let title = format!("`{command} {}`", VERSION.join(" "));
        let why = format!("could not start {title}");
        let checked = ask_version(asked.into(), &title, why, check).await;
        checked.map_err(|error| refused(describe(&error)))
    }
}

/// Without the [file](Login::file), an agent would make a new one, and could put an old login of
/// the user in it.
pub(super) fn check_file(login: &Login, home: &Path) -> Result<(), String> {
    let Some(file) = login.file.map(|file| home.join(file)) else {
        return Ok(());
    };
    match file.try_exists() {
        Ok(true) => Ok(()),
        Ok(false) => Err(format!("{} with its logins is not there", file.display())),
        Err(error) => Err(format!("could not look for {}: {error}", file.display())),
    }
}

/// Fails, with why for the user, if the program would not keep a login in the home of an account.
pub(super) async fn check_program(kind: Kind, asked: (Command, String)) -> Result<(), Error> {
    let Some(check) = kind.login().and_then(|login| login.check_version) else {
        return Ok(());
    };
    let (command, title) = asked;
    ask_version(command, &title, not_started(kind, &title), check).await
}

async fn ask_version(
    command: Command,
    title: &str,
    not_started: String,
    check: CheckVersion,
) -> Result<(), Error> {
    let printed = run(command, title, not_started, Stdio::piped()).await?;
    check(&printed).map_err(Error::other)
}

/// An error never has a part of what the command printed. No process of it is left then.
pub(super) async fn run(
    mut command: Command,
    title: &str,
    not_started: String,
    stdout: Stdio,
) -> Result<Vec<u8>, Error> {
    command
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true);
    let mut child = spawn(&mut command).map_err(|error| Error::failed(not_started, error))?;
    let group = child.id().and_then(ProcessGroup::orphan);
    let group = group.map(KillOnDrop::new);
    let stdout = child.stdout.take();
    let ended = timeout(LIMIT, child.wait()).await;
    drop(child);
    if let Some(group) = group {
        group.kill().await?;
    }
    match ended {
        Ok(Ok(status)) if status.success() => {}
        Ok(Ok(status)) => {
            let how = describe_exit(status);
            return Err(Error::other(format!("{title} {how}")));
        }
        Ok(Err(error)) => return Err(Error::failed(format!("could not wait for {title}"), error)),
        Err(_) => {
            return Err(Error::other(format!(
                "{title} did not end within {LIMIT:?}"
            )));
        }
    }
    let mut printed = Vec::new();
    if let Some(stdout) = stdout {
        // Something that the program left running outside its group can keep the pipe open.
        let mut stdout = stdout.take(PRINTED_LIMIT);
        let read = timeout(READ_LIMIT, stdout.read_to_end(&mut printed)).await;
        let read = read.unwrap_or_else(|elapsed| Err(elapsed.into()));
        read.map_err(|error| Error::failed(format!("could not read what {title} says"), error))?;
    }
    Ok(printed)
}
