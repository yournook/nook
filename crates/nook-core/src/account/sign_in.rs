//! Signing in and out, which the agent does itself.
//!
//! The sign-in runs on a terminal of the daemon, so that it also works for a client on another
//! machine. A client sees what it prints. Nook keeps none of it, and an error names only the
//! command and how it ended, because the output can have a part of the login.
//!
//! Only the program of the kind itself does it, never a command with another name. Such a script
//! can name another home, and a sign-out would then end a login that is not of the account.

use std::fs::OpenOptions;
use std::process::Stdio;
use std::time::Duration;

use nook_agent::{Kind, Login};
use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::task::spawn_blocking;

use super::file::Unfinished;
use super::program::{check_program, run, version};
use super::{AccountKey, AccountName, AccountReport, Accounts, Changing, Purpose, gone};
use crate::Error;
use crate::environment::Environment;
use crate::error::{describe, describe_exit};
use crate::step::{End, TERM};
use crate::supervisor::Supervisor;
use crate::terminal::{self, Attachment, Host, TerminalSize};

/// How long nothing may happen on the terminal of a sign-in. The user can be in a browser
/// meanwhile.
const SIGN_IN_LIMIT: Duration = Duration::from_mins(15);

/// The side of the client that signs in. Dropping it cancels the sign-in.
#[derive(Debug)]
pub struct SigningIn {
    pub(crate) attachment: Attachment,
    pub(crate) outcome: Outcome,
}

/// What comes of a sign-in.
#[derive(Debug)]
pub(crate) struct Outcome {
    added: oneshot::Receiver<Result<AccountReport, NotAdded>>,
    /// Nothing is sent. The other side waits for its end.
    _cancel: oneshot::Sender<()>,
}

/// Why there is no account after a sign-in.
#[derive(Debug)]
pub(crate) struct NotAdded {
    pub(crate) error: Error,
    /// Whether the agent ended by itself, so that its terminal says why. If something else ended
    /// it, a code that is still there may be valid.
    pub(crate) says_why: bool,
}

impl Outcome {
    /// The account once it is there, or why there is none.
    pub(crate) async fn added(self) -> Result<AccountReport, NotAdded> {
        let added = self.added.await;
        added.unwrap_or_else(|_| {
            Err(NotAdded {
                error: Error::daemon_stopping(),
                says_why: false,
            })
        })
    }
}

/// The side that runs the sign-in.
#[derive(Debug)]
pub(crate) struct SignIn {
    changing: Changing,
    host: Host,
    added: oneshot::Sender<Result<AccountReport, NotAdded>>,
    cancelled: oneshot::Receiver<()>,
    /// See [`NotAdded::says_why`].
    says_why: bool,
}

/// The arguments with which an agent signs in or out.
pub(super) type Args = fn(&Login) -> &'static [&'static str];

impl Accounts {
    /// Makes a new account, and the two sides of the sign-in in it. A client with a screen of
    /// `size` gets the first one.
    ///
    /// # Errors
    ///
    /// Fails, and makes nothing, if the kind can have only one account, if the name is taken,
    /// and if the home cannot be made.
    pub(crate) fn sign_in(
        &self,
        kind: Kind,
        name: AccountName,
        size: TerminalSize,
    ) -> Result<(SigningIn, SignIn), Error> {
        let changing = self.begin_adding(kind, name)?;
        let (host, terminal) = terminal::channel();
        let (cancel, cancelled) = oneshot::channel();
        let (sender, added) = oneshot::channel();
        let outcome = Outcome {
            added,
            _cancel: cancel,
        };
        let signing_in = SigningIn {
            attachment: terminal.attach(size),
            outcome,
        };
        let sign_in = SignIn {
            changing,
            host,
            added: sender,
            cancelled,
            says_why: false,
        };
        Ok((signing_in, sign_in))
    }

    /// The program of the account `key` with each of `args`, in an environment in which it finds
    /// the home of the account and no other login, and what people read about it. The settings are
    /// read once, so it is the same program each time.
    pub(super) async fn signing<const N: usize>(
        &self,
        key: AccountKey,
        args: [Args; N],
    ) -> Result<[(Command, String); N], Error> {
        let this = self.clone();
        let made = spawn_blocking(move || {
            let login = key.kind.login().ok_or_else(gone)?;
            let (program, environment) = this.own_program(key.kind)?;
            let (home, variable) = this.open_home(key, &environment)?;
            let others = { environment.variables().iter() }
                .filter(|(name, _)| login.variables().all(|it| *name != it));
            let environment = Environment::from_iter(others);
            let dirs = login.signing.iter();
            let dirs = dirs.map(|(name, dir)| (name, home.own.join(dir)));
            Ok(args.map(|args| {
                let mut command = std::process::Command::new(&program);
                environment
                    .apply_alone(&mut command)
                    .envs([(&variable.0, &variable.1)])
                    .envs(dirs.clone())
                    .args(args(login))
                    .current_dir(&home.own);
                let title = format!("`{program} {}`", args(login).join(" "));
                (command.into(), title)
            }))
        });
        made.await.expect("reading the settings does not panic")
    }

    /// Lets the agent of the account `key` sign out. No process of it is left then. If it cannot
    /// do that, only its server ends here, and the login when the home is deleted.
    async fn sign_out(&self, key: AccountKey) -> Result<(), Error> {
        if !key.kind.login().is_some_and(Login::signs_out) {
            let ended = self.end_server(key).await;
            return ended.map_err(|error| Error::failed("its server did not end", error));
        }
        let args: [Args; 1] = [|login| login.sign_out.args()];
        let [(command, title)] = self.signing(key, args).await?;
        let why = not_started(key.kind, &title);
        let done = run(command, &title, why, Stdio::null()).await;
        done.map(drop)
    }

    /// Removes the account `key`: its agent signs out, unless `without_sign_out`, and then its
    /// home is deleted. If new agents used it, they use the login that they find by themselves.
    ///
    /// # Errors
    ///
    /// Fails if an agent works with the account, and if the agent cannot sign out. The account
    /// is then as it was. One that is left over goes also if the agent cannot sign out, because
    /// it can have done that before.
    pub(crate) async fn remove(
        &self,
        key: AccountKey,
        without_sign_out: bool,
    ) -> Result<(), Error> {
        let (_changing, before) = self.begin_removal(key, without_sign_out)?;
        self.wait_for_questions(key).await;
        match before {
            None if !without_sign_out => match self.sign_out(key).await {
                Ok(()) => self.delete(key),
                Err(error) => {
                    let error = describe(&error);
                    if let Err(left) = self.mark(key, None) {
                        let left = describe(&left);
                        return Err(Error::other(format!(
                            "signing out failed: {error}; the account can only be removed now, \
                             because Nook could not keep it: {left}"
                        )));
                    }
                    Err(Error::other(format!(
                        "the account stays, because signing out failed: {error}; `nook account \
                         remove --without-sign-out` deletes it all the same"
                    )))
                }
            },
            Some(Unfinished::Adding | Unfinished::Removing) if !without_sign_out => {
                self.give_up(key).await
            }
            _ => self.delete(key),
        }
    }

    /// Takes over what an earlier daemon has not finished. Without the file there is nothing,
    /// and the clients are told why.
    pub(crate) fn unfinished(&self) -> Vec<(Changing, Unfinished)> {
        let mut uses = self.uses();
        let file = self.load();
        let mut unfinished: Vec<_> = file.map_or_default(|file| file.unfinished().collect());
        unfinished.retain(|(key, _)| !uses.contains(&(*key, Purpose::Change)));
        uses.extend(unfinished.iter().map(|(key, _)| (*key, Purpose::Change)));
        self.show(&uses);
        let changing = |key| Changing {
            accounts: self.clone(),
            key,
        };
        let unfinished = unfinished.into_iter();
        unfinished.map(|(key, it)| (changing(key), it)).collect()
    }

    /// Goes on with what is `unfinished`. An account in which nobody has signed in goes. One that
    /// was being removed is left over if signing out fails, for a person to decide.
    pub(crate) async fn finish(self, unfinished: Vec<(Changing, Unfinished)>) {
        for (changing, unfinished) in unfinished {
            let key = changing.key;
            let done = match unfinished {
                Unfinished::Adding => self.give_up(key).await,
                Unfinished::Removing => match self.sign_out(key).await {
                    Ok(()) => self.delete(key),
                    Err(error) => Err(error),
                },
                Unfinished::Deleting => self.delete(key),
            };
            if let Err(error) = done {
                let error = describe(&error);
                tracing::warn!(error, "could not finish what was begun with an account");
            }
        }
    }

    /// Leaves nothing of the account `key`, in which perhaps nobody is signed in. The agent can
    /// have stored something all the same, so it signs out, which fails if there is nothing. Only
    /// a server that does not end keeps the account: nobody would find it without the home, and
    /// it can have a login.
    async fn give_up(&self, key: AccountKey) -> Result<(), Error> {
        if let Err(error) = self.sign_out(key).await {
            let error = describe(&error);
            // Then only ending the server can have failed.
            if !key.kind.login().is_some_and(Login::signs_out) {
                return Err(Error::other(format!(
                    "{error}; `nook account remove --without-sign-out` deletes the account all \
                     the same"
                )));
            }
            tracing::info!(error, "could not sign out of an account that is left over");
        }
        self.delete(key)
    }
}

/// Says that the command `title`, which signs in or out, did not start.
pub(super) fn not_started(kind: Kind, title: &str) -> String {
    let program = kind.program();
    format!("could not start {title}, and only the program {program} itself signs in and out")
}

impl SignIn {
    /// Runs the sign-in to its end, and then tells the client. The account is there only if the
    /// agent says that it worked. If the daemon stops, the next one tidies up.
    pub(crate) async fn run(mut self, supervisor: &Supervisor) {
        let signed_in = self.sign_in(supervisor).await;
        let (accounts, key) = (self.changing.accounts.clone(), self.changing.key);
        // The client gets the outcome after everything that the terminal showed.
        drop(self.host);
        let signed_in = match signed_in.and_then(|()| accounts.mark(key, None)) {
            Ok(()) => Ok(()),
            Err(error) if supervisor.is_stopping() => Err(error),
            Err(error) => Err(match accounts.give_up(key).await {
                Ok(()) => error,
                Err(left) => {
                    let (error, left) = (describe(&error), describe(&left));
                    Error::other(format!("{error}; something of it is left: {left}"))
                }
            }),
        };
        // Nobody removes the account while its server ends. If there is none to end, or no account,
        // clients see from now on what there is.
        let has_server = signed_in.is_ok() && accounts.has_server(key);
        let changing = has_server.then_some(self.changing);
        if signed_in.is_ok() {
            // Now there is a choice, so what decides in its place matters. The clients are told
            // if that is not known.
            let accounts = accounts.clone();
            let _ = spawn_blocking(move || accounts.look_again()).await;
        }
        let added = signed_in.and_then(|()| {
            let list = accounts.watch();
            let report = list.borrow().find(key).cloned();
            report.ok_or_else(gone)
        });
        let says_why = self.says_why;
        // It fails if the client is gone.
        let _ = { self.added }.send(added.map_err(|error| NotAdded { error, says_why }));
        // The account is there by now, so neither a client that leaves nor a daemon that is killed
        // loses it. If the server stays, removing the account ends it, or says why it cannot.
        if let Some(_changing) = changing {
            let ended = tokio::select! {
                ended = accounts.end_server(key) => ended,
                () = supervisor.stopping() => Err(Error::daemon_stopping()),
            };
            if let Err(error) = ended {
                let error = describe(&error);
                tracing::info!(error, "could not end the server of a sign-in");
            }
        }
    }

    async fn sign_in(&mut self, supervisor: &Supervisor) -> Result<(), Error> {
        let Changing { accounts, key } = &self.changing;
        let args: [Args; 2] = [version, |login| login.sign_in];
        let [asked, (mut command, title)] = accounts.signing(*key, args).await?;
        let checked = tokio::select! {
            checked = check_program(key.kind, asked) => checked,
            _ = &mut self.cancelled => Err(Error::other("it was cancelled")),
            () = supervisor.stopping() => Err(Error::daemon_stopping()),
        };
        checked.map_err(|error| {
            let why = describe(&error);
            Error::other(format!("no account was added: {why}"))
        })?;
        command.env("TERM", TERM);
        let home = command.as_std().get_current_dir().map(ToOwned::to_owned);
        let nowhere = OpenOptions::new().write(true).open("/dev/null");
        let nowhere = nowhere.map_err(|error| Error::failed("could not open /dev/null", error))?;
        // The recording is in the home for a moment, so that no two sign-ins share it.
        let (pts, mut screen) = self.host.open(&home.unwrap_or_default(), nowhere)?;
        let spawned = supervisor.spawn(command, Some(pts)).map_err(|error| {
            let why = not_started(key.kind, &title);
            Error::failed(format!("no account was added: {why}"), error)
        })?;
        let pgid = spawned.pgid;
        let end = tokio::select! {
            // One that has ended well counts, also if the client leaves at the same moment.
            biased;
            exit = spawned.wait() => exit.map(End::Exited),
            _ = &mut self.cancelled => Ok(End::Interrupted),
            end = screen.until_over(SIGN_IN_LIMIT) => end,
        };
        let stopped = tokio::select! {
            stopped = supervisor.stop(pgid) => stopped,
            // It cannot finish its exit while nobody reads its output.
            never = screen.forever() => match never {},
        };
        let shown = screen.finish();
        let why = match end? {
            End::Exited(status) if status.success() => {
                // The person is signed in, so an error of Nook after that must not undo it.
                if let Err(error) = stopped.and(shown) {
                    let error = describe(&error);
                    tracing::warn!(error, "could not tidy up after a sign-in");
                }
                return Ok(());
            }
            End::Exited(status) => {
                // A daemon that stops ends it, too.
                self.says_why = !supervisor.is_stopping();
                format!("{title} {}", describe_exit(status))
            }
            End::Interrupted | End::Finished => format!("{title} was cancelled"),
            End::TimedOut => format!("nothing happened in {title} for {SIGN_IN_LIMIT:?}"),
        };
        Err(Error::other(format!("no account was added: {why}")))
    }
}
