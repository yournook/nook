//! Whether the program of an agent keeps to the home of an account, and what else is asked of it
//! without a terminal.
//!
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

use super::sign_in::{Args, not_started};
use super::{AccountKey, Accounts, InUse, is_program_of};
use crate::Error;
use crate::environment::Environment;
use crate::error::{describe, describe_exit};
use crate::spawn::spawn;
use crate::supervisor::{KillOnDrop, ProcessGroup};

/// How long the program may take. It asks nobody.
const LIMIT: Duration = Duration::from_secs(30);

/// How long reading what it has printed may take, once it has ended.
const READ_LIMIT: Duration = Duration::from_secs(5);

/// The most bytes that are read of what it prints.
const PRINTED_LIMIT: u64 = 1024;

const VERSION: &[&str] = &["--version"];

impl InUse {
    /// Fails, with why for the user, if an agent that runs `command` with `args` in `dir` and
    /// `environment` can work with another login than that of this account. The caller drops it if
    /// that takes too long.
    pub(crate) async fn check(
        &self,
        command: &str,
        args: &[String],
        environment: &Environment,
        dir: &Path,
    ) -> Result<(), Error> {
        let (AccountKey { kind, .. }, _) = self.own;
        let (Some(used), Some(login)) = (&self.used, kind.login()) else {
            return Ok(());
        };
        let refused = |why: String| {
            let name = used.name.as_str();
            Error::other(format!("the agent cannot use the account {name:?}: {why}"))
        };
        (login.check_args)(args).map_err(refused)?;
        // Nobody knows what a script does, and the clients are told so.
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

impl Accounts {
    /// Whether a sign-in to the account `key` can have left a server running, which has the login.
    pub(super) fn has_server(&self, key: AccountKey) -> bool {
        let server = key.kind.login().and_then(|login| login.sign_out.server());
        let (Some(server), Some(id)) = (server, key.id) else {
            return false;
        };
        let server = self.0.nook.account_home(id).join(server);
        // One that cannot be looked for can be there.
        server.try_exists().unwrap_or(true)
    }

    /// Ends the server that a sign-in to the account `key` has left running, if there is one.
    /// Nobody finds it without the home.
    pub(super) async fn end_server(&self, key: AccountKey) -> Result<(), Error> {
        if !self.has_server(key) {
            return Ok(());
        }
        let ended = timeout(LIMIT, async {
            let args: [Args; 2] = [version, |login| login.sign_out.args()];
            let [asked, (command, title)] = self.signing(key, args).await?;
            // Another version could take the arguments for something else.
            check_program(key.kind, asked).await?;
            let why = not_started(key.kind, &title);
            run(command, &title, why, Stdio::null()).await.map(drop)
        });
        ended.await.unwrap_or_else(|_| {
            let title = key.kind.title();
            Err(Error::other(format!(
                "{title} was not done with it within {LIMIT:?}"
            )))
        })
    }
}

/// The arguments with which a program is asked for its version.
pub(super) fn version(_: &Login) -> &'static [&'static str] {
    VERSION
}

/// Fails, with why for the user, if the program of `kind` that `asked` asks for its version, and
/// that people know by the other text, would not keep a login in the home of an account.
pub(super) async fn check_program(kind: Kind, asked: (Command, String)) -> Result<(), Error> {
    let Some(check) = kind.login().and_then(|login| login.check_version) else {
        return Ok(());
    };
    let (command, title) = asked;
    ask_version(command, &title, not_started(kind, &title), check).await
}

/// Fails if the program that `command` asks for its version does not pass `check`.
async fn ask_version(
    command: Command,
    title: &str,
    not_started: String,
    check: CheckVersion,
) -> Result<(), Error> {
    let printed = run(command, title, not_started, Stdio::piped()).await?;
    check(&printed).map_err(Error::other)
}

/// Runs `command`, which people know as `title`, and returns what it printed to `stdout`, if that
/// is a pipe. An error never has a part of that. No process of it is left then.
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
        // It is in the pipe by now, which something that the program left running can keep open
        // only outside its group.
        let mut stdout = stdout.take(PRINTED_LIMIT);
        let read = timeout(READ_LIMIT, stdout.read_to_end(&mut printed)).await;
        let read = read.unwrap_or_else(|elapsed| Err(elapsed.into()));
        read.map_err(|error| Error::failed(format!("could not read what {title} says"), error))?;
    }
    Ok(printed)
}
