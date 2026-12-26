//! What a person does with the accounts of the agents, see [`crate::account`].

use nook_agent::Kind;
use tokio::sync::oneshot;

use super::Scheduler;
use crate::Error;
use crate::account::sign_in::SigningIn;
use crate::account::{AccountKey, AccountList, AccountName, Accounts};
use crate::terminal::TerminalSize;

impl Scheduler {
    pub(crate) fn accounts(&self) -> &Accounts {
        &self.0.accounts
    }

    /// The accounts, and why the choice does not count for some agents.
    pub(crate) async fn list_accounts(&self) -> Result<AccountList, Error> {
        self.blocking(|this| this.0.accounts.look_again()).await
    }

    /// Looks again for what decides in place of the choice, if there is one, and for the accounts
    /// if they could not be read. Clients that watch the accounts see what comes of it.
    pub(crate) async fn look_again_at_accounts(&self) -> Result<(), Error> {
        self.blocking(|this| {
            if this.0.accounts.may_have_news() {
                let _ = this.0.accounts.look_again();
            }
            Ok(())
        })
        .await
    }

    /// Makes a new account and starts the sign-in in it, for a client with a screen of `size`.
    /// The daemon waits for its end like for that of a task.
    pub(crate) async fn add_account(
        &self,
        kind: Kind,
        name: AccountName,
        size: TerminalSize,
    ) -> Result<SigningIn, Error> {
        self.blocking(move |this| {
            let mut running = this.running();
            let running = running.as_mut().ok_or_else(Error::daemon_stopping)?;
            let (signing_in, sign_in) = this.0.accounts.sign_in(kind, name, size)?;
            let supervisor = this.0.supervisor.clone();
            let tasks = &mut running.tasks;
            tasks.spawn(async move { sign_in.run(&supervisor).await });
            Ok(signing_in)
        })
        .await
    }

    /// Lets every agent that starts from now on use the account `key`.
    pub(crate) async fn use_account(&self, key: AccountKey) -> Result<AccountList, Error> {
        self.blocking(move |this| {
            this.0.accounts.choose(key)?;
            Ok(this.0.accounts.after_change())
        })
        .await
    }

    pub(crate) async fn rename_account(
        &self,
        key: AccountKey,
        name: AccountName,
    ) -> Result<AccountList, Error> {
        self.blocking(move |this| {
            this.0.accounts.rename(key, name)?;
            Ok(this.0.accounts.after_change())
        })
        .await
    }

    /// Removes the account `key` as [`Accounts::remove`] does. It goes on if the client leaves,
    /// and the daemon waits for its end like for that of a task.
    pub(crate) async fn remove_account(
        &self,
        key: AccountKey,
        without_sign_out: bool,
    ) -> Result<AccountList, Error> {
        let (sender, removed) = oneshot::channel();
        let accounts = self.0.accounts.clone();
        let remove = async move {
            // It fails if the client is gone.
            let _ = sender.send(accounts.remove(key, without_sign_out).await);
        };
        {
            let mut running = self.running();
            let running = running.as_mut().ok_or_else(Error::daemon_stopping)?;
            running.tasks.spawn(remove);
        }
        removed.await.map_err(|_| Error::daemon_stopping())??;
        self.blocking(|this| Ok(this.0.accounts.after_change()))
            .await
    }
}
