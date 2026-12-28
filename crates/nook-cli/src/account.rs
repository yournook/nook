//! `nook account`: manage the accounts of the agents.

use std::fmt::Write as _;
use std::io;

use anyhow::{Context, anyhow};
use clap::{Args, Subcommand};
use nook_client::Address;
use nook_client::text::one_line;
use nook_core::account::{AccountKey, AccountList, AccountName, AccountReport, Override, Script};
use nook_core::config::Kind;
use nook_core::protocol::Request;
use serde::Serialize;

use crate::status::{JSON_VERSION, table};
use crate::{host, session, terminal};

#[derive(Debug, Subcommand)]
pub enum AccountCommand {
    /// List the accounts, with a * at those that new agents use.
    ///
    /// The account `default` is the login that the agent has without Nook.
    List {
        /// Print JSON, in the shape that docs/status-json/accounts.md describes.
        #[arg(long)]
        json: bool,
    },
    /// Add an account and sign in to it, which the agent itself does in this terminal.
    ///
    /// The account shares your settings, instructions, skills, and plugins, but not the
    /// login and the conversations. New agents use it only after `nook account use`.
    /// ctrl+g q cancels the sign-in, and then there is no account.
    Add {
        /// claude-code, codex, or opencode.
        #[arg(value_parser = kind)]
        kind: Kind,
        /// The name of the new account, with at most 20 characters.
        name: AccountName,
    },
    /// Let every agent that starts from now on use an account, in all projects.
    ///
    /// An agent that runs keeps its account, and a resumed one uses the account in which
    /// its conversation began.
    Use(Which),
    /// Give an account another name.
    Rename {
        #[command(flatten)]
        account: Which,
        /// The new name, with at most 20 characters.
        new_name: AccountName,
    },
    /// Sign out of an account and delete it.
    ///
    /// Asks first. Only `y` or `yes` removes it. It is refused while an agent works with the
    /// account. A task whose conversation began in it can be retried but not resumed. The
    /// logins of opencode are only deleted here, without signing out, and may stay valid.
    Remove {
        #[command(flatten)]
        account: Which,
        /// Remove it without a question.
        #[arg(long)]
        yes: bool,
        /// Delete it also if the agent cannot sign out. The login may stay valid then.
        #[arg(long)]
        without_sign_out: bool,
    },
}

/// Names an account that is there.
#[derive(Debug, Args)]
pub struct Which {
    /// claude-code, codex, or opencode.
    #[arg(value_parser = kind)]
    kind: Kind,
    /// The name of the account.
    name: String,
}

/// The kind called `name`, if it can have several accounts. The program is a name for it too.
fn kind(name: &str) -> Result<Kind, String> {
    let mut kinds = Kind::all().filter(|kind| kind.login().is_some());
    kinds
        .find(|kind| [kind.name(), kind.program()].contains(&name))
        .ok_or_else(|| "expected claude-code, codex, or opencode".to_owned())
}

pub fn run(daemon: &Address, command: AccountCommand) -> anyhow::Result<()> {
    if matches!(command, AccountCommand::Add { .. }) {
        session::ensure_terminal()?;
    }
    let mut connection = host::connect(daemon)?;
    let mut request = |request| connection.accounts(&request);
    match command {
        AccountCommand::List { json } => {
            let list = request(Request::ListAccounts)?;
            terminal::print(&if json { to_json(&list)? } else { listed(&list) })
        }
        AccountCommand::Add { kind, name } => {
            let account = session::sign_in(connection, kind, name)?;
            let choose = format!("account use {} '{}'", kind.name(), account.name);
            terminal::print(&format!(
                "added {}; `{}` lets new agents use it\n",
                titled(&account),
                host::command_for(daemon, &choose)
            ))
        }
        AccountCommand::Use(which) => {
            let account = which.find(&request(Request::ListAccounts)?)?;
            let list = request(Request::UseAccount(account.key))?;
            terminal::print(&used(&list, account.key))
        }
        AccountCommand::Rename { account, new_name } => {
            let account = account.find(&request(Request::ListAccounts)?)?;
            let renamed = format!(
                "renamed {} to \"{}\"\n",
                titled(&account),
                new_name.as_str()
            );
            request(Request::RenameAccount {
                account: account.key,
                name: new_name,
            })?;
            terminal::print(&renamed)
        }
        AccountCommand::Remove {
            account,
            yes,
            without_sign_out,
        } => {
            let account = account.find(&request(Request::ListAccounts)?)?;
            // The daemon refuses to remove the default one, so nobody is asked about that.
            let asks = !yes && account.key.id.is_some();
            if asks && !agrees(&account, without_sign_out)? {
                return terminal::print(&format!("{} stays\n", titled(&account)));
            }
            request(Request::RemoveAccount {
                account: account.key,
                without_sign_out,
            })?;
            terminal::print(&format!("removed {}\n", titled(&account)))
        }
    }
}

impl Which {
    fn find(&self, list: &AccountList) -> anyhow::Result<AccountReport> {
        let mut accounts = list.of(self.kind);
        let found = accounts.find(|account| account.name == self.name.trim());
        found.cloned().ok_or_else(|| {
            let names: Vec<_> = list.of(self.kind).map(|it| it.name.as_str()).collect();
            let (title, names) = (self.kind.title(), names.join(", "));
            anyhow!(
                "there is no account {:?} of {title}, only: {names}",
                self.name
            )
        })
    }
}

/// How a sentence names `account`.
fn titled(account: &AccountReport) -> String {
    let title = account.key.kind.title();
    format!("the account \"{}\" of {title}", account.name)
}

/// Asks whether to remove `account`.
fn agrees(account: &AccountReport, without_sign_out: bool) -> anyhow::Result<bool> {
    terminal::print(&removal(account, without_sign_out))?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}

/// What removing `account` does, and the question whether to do it.
fn removal(account: &AccountReport, without_sign_out: bool) -> String {
    let kind = account.key.kind;
    let signs_out = if kind.login().is_some_and(|login| login.sign_out.is_none()) {
        "Nook deletes its logins and conversations, but cannot sign out, so the logins may stay \
         valid at the providers. What you did in OpenCode meanwhile can be in this account and \
         goes with it."
    } else if without_sign_out {
        "Its login may stay valid, because nobody signs out."
    } else if account.is_left_over {
        "Its login may stay valid if Nook cannot sign out of it."
    } else {
        "Nook signs out of it."
    };
    let is_chosen = if account.is_chosen {
        " New agents use \"default\" then."
    } else {
        ""
    };
    format!(
        "{signs_out} A task whose conversation began in it cannot be resumed anymore.{is_chosen}\n\
         Remove {}? [y/N] ",
        titled(account)
    )
}

/// Says that new agents use the account `key`, and which ones do not.
fn used(list: &AccountList, key: AccountKey) -> String {
    let account = list.find(key).map_or("", |account| &account.name);
    let mut text = format!("new agents of {} use \"{account}\"\n", key.kind.title());
    let others = list.of(key.kind).filter(|it| it.key != key);
    for other in others.filter(|it| it.running > 0) {
        let _ = writeln!(text, "{} \"{}\"", stays(other.running), other.name);
    }
    text + &doubted(list.doubts(key.kind))
}

/// The sentences `doubts`, each on a line of its own. A command and a name in them are from the
/// settings of a repository.
fn doubted(doubts: impl Iterator<Item = String>) -> String {
    doubts.map(|doubt| one_line(&doubt) + "\n").collect()
}

fn stays(running: usize) -> String {
    match running {
        1 => "1 agent that runs keeps".to_owned(),
        _ => format!("{running} agents that run keep"),
    }
}

/// The accounts of each kind, and why the choice does not count for some agents.
fn listed(list: &AccountList) -> String {
    let mut text = String::new();
    for kind in Kind::all().filter(|kind| list.of(*kind).next().is_some()) {
        let _ = writeln!(text, "{}", kind.title());
        let rows = list.of(kind).map(|account| {
            let mark = if account.is_chosen { "*" } else { " " };
            let says = match account.running {
                _ if account.is_left_over => "left over, can only be removed".to_owned(),
                0 => String::new(),
                1 => "1 agent runs".to_owned(),
                running => format!("{running} agents run"),
            };
            [mark.to_owned(), account.name.clone(), says]
        });
        let rows: Vec<_> = rows.collect();
        for row in table("  ", &rows).lines() {
            let _ = writeln!(text, "{}", row.trim_end());
        }
    }
    text + &doubted(Kind::all().flat_map(|kind| list.doubts(kind)))
}

/// What `--json` prints.
#[derive(Debug, Serialize)]
struct Output<'a> {
    version: u32,
    accounts: Vec<Account<'a>>,
    overrides: &'a [Override],
    scripts: &'a [Script],
}

#[derive(Debug, Serialize)]
struct Account<'a> {
    kind: Kind,
    name: &'a str,
    is_chosen: bool,
    running: usize,
    is_left_over: bool,
}

fn to_json(list: &AccountList) -> anyhow::Result<String> {
    let accounts = list.accounts.iter().map(|account| Account {
        kind: account.key.kind,
        name: &account.name,
        is_chosen: account.is_chosen,
        running: account.running,
        is_left_over: account.is_left_over,
    });
    let output = Output {
        version: JSON_VERSION,
        accounts: accounts.collect(),
        overrides: &list.overrides,
        scripts: &list.scripts,
    };
    let json = serde_json::to_string_pretty(&output).context("could not write the JSON")?;
    Ok(json + "\n")
}

#[cfg(test)]
mod tests;
