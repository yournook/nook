//! What a person does with the accounts of the agents, see [`crate::account`].

use std::time::Duration;

use nook_agent::Kind;
use tokio::sync::oneshot;
use tokio::time::timeout;

use super::Scheduler;
use crate::Error;
use crate::account::sign_in::SigningIn;
use crate::account::{AccountKey, AccountList, AccountName, Accounts};
use crate::error::describe;
use crate::terminal::TerminalSize;

/// How long a client waits while Nook reads the settings of every project.
const LOOK_LIMIT: Duration = Duration::from_secs(2);

impl Scheduler {
    pub(crate) fn accounts(&self) -> &Accounts {
        &self.0.accounts
    }

    /// The accounts, and why the choice does not count for some agents.
    pub(crate) async fn list_accounts(&self) -> Result<AccountList, Error> {
        self.blocking(|this| this.0.accounts.look_again()).await
    }

    /// Looks again for all that [`Accounts::look_again`] finds. Clients that watch the accounts see
    /// what comes of it, also if it takes longer than this waits: one project on a disk that does
    /// not answer must not keep the usage from them.
    pub(crate) async fn look_again_at_accounts(&self) {
        let look = self.blocking(|this| {
            if let Err(error) = this.0.accounts.look_again() {
                let error = describe(&error);
                tracing::warn!(error, "could not look for what decides about the accounts");
            }
        });
        // It goes on without this.
        let _ = timeout(LOOK_LIMIT, look).await;
    }

    /// Does that each time that the projects have changed, because another one can have other
    /// agents. Never returns.
    pub(crate) async fn look_again_when_projects_change(self) {
        let mut changed = self.0.projects_changed.subscribe();
        // It fails only if the sender is gone, which `self` has.
        while changed.changed().await.is_ok() {
            self.look_again_at_accounts().await;
        }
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
