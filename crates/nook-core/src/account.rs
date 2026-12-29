//! The accounts with which the agents of one kind work.
//!
//! An agent keeps its login in a directory, its home ([`Login`]). Nook gives each further account
//! a home below `~/.nook/accounts` and names it to the agent when it starts one. It never opens
//! a login: only the agent signs in and out. The home that the agent finds by itself is the
//! account `default`. Nook then names no home, because on macOS the agent looks for the login of
//! a named home in another place, also if it is the same directory.
//!
//! Not every version of an agent and not all of its arguments keep to the home that is named, so
//! whoever starts one with a further account asks [`InUse::check`] first.
//!
//! `~/.nook/accounts.toml` has the names and which account new agents use. The daemon alone
//! changes it, and reads it again each time. An account that is being added or removed is marked
//! there until that is over, so that the next daemon can finish what a killed one began.
//!
//! Everything that starts an agent asks [`Accounts::begin`] first. What it returns also keeps the
//! account from being removed until the agent has ended. While the account is being removed, the
//! start waits, because the account stays if its agent cannot sign out.

pub(crate) mod event;
mod file;
mod list;
mod program;
pub(crate) mod sign_in;

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::Duration;

use nook_agent::{Kind, Login};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::task::spawn_blocking;
use tokio::time::{sleep, timeout};

use crate::Error;
use crate::account::event::AccountUsed;
use crate::account::file::{Entry, File, Unfinished};
use crate::config::{Agent, load_project};
use crate::environment::Environment;
use crate::error::describe;
use crate::paths::NookDir;
use crate::private;
use crate::project::Registry;
use crate::resume::Conversation;

pub use list::{AccountList, AccountReport, Override, Script};
pub(crate) use program::check_lead;

/// The name of the account whose login the agent finds by itself.
pub const DEFAULT: &str = "default";

/// The most characters of a name, which is in the last row of the board.
const NAME_LIMIT: usize = 20;

/// How long a client waits while Nook reads the settings of every project.
const LOOK_LIMIT: Duration = Duration::from_secs(2);

/// How often is looked whether a question that was given up is over.
const QUESTION_POLL: Duration = Duration::from_millis(10);

/// Names the home of an account, and never changes. On macOS, Claude Code finds a login by the
/// path of the home, so this is in the path and the name that the user can change is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AccountId(u32);

impl fmt::Display for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:08x}", self.0)
    }
}

impl From<AccountId> for String {
    fn from(id: AccountId) -> Self {
        id.to_string()
    }
}

impl TryFrom<String> for AccountId {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let id = u32::from_str_radix(&text, 16).map(Self).ok();
        // Only the form in which it is written, because it names a directory.
        id.filter(|id| id.to_string() == text)
            .ok_or_else(|| format!("{text:?} is not the ID of an account"))
    }
}

/// An account, as requests name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountKey {
    pub kind: Kind,
    /// `None` for [`DEFAULT`].
    #[serde(rename = "account", default, skip_serializing_if = "Option::is_none")]
    pub id: Option<AccountId>,
}

/// The account [`DEFAULT`] of a kind.
impl From<Kind> for AccountKey {
    fn from(kind: Kind) -> Self {
        Self { kind, id: None }
    }
}

/// The name of an account: letters, digits, spaces, and `-_.@+`, at most 20 of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AccountName(String);

impl AccountName {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for AccountName {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, String> {
        let name = name.trim();
        let is_known = |char: char| char.is_alphanumeric() || " -_.@+".contains(char);
        let why = if name.is_empty() {
            "it is blank".to_owned()
        } else if name.chars().count() > NAME_LIMIT {
            format!("it has more than {NAME_LIMIT} characters")
        } else if !name.chars().all(is_known) {
            "use only letters, digits, spaces, and -_.@+".to_owned()
        } else if name == DEFAULT {
            "that is the login that is there without Nook".to_owned()
        } else {
            return Ok(Self(name.to_owned()));
        };
        Err(format!("invalid account name {name:?}: {why}"))
    }
}

impl TryFrom<String> for AccountName {
    type Error = String;

    fn try_from(name: String) -> Result<Self, String> {
        name.parse()
    }
}

impl From<AccountName> for String {
    fn from(name: AccountName) -> Self {
        name.0
    }
}

/// The accounts, and who uses them now. Clones share them.
#[derive(Debug, Clone)]
pub struct Accounts(Arc<Inner>);

#[derive(Debug)]
struct Inner {
    nook: NookDir,
    /// The one that the `[env]` of a project is applied to.
    environment: Environment,
    /// One entry for each agent that runs, and for each question about the usage. Locked also
    /// while the file is read and changed, so that no agent starts with an account that is just
    /// being removed.
    uses: Mutex<Uses>,
    /// What clients see.
    list: watch::Sender<AccountList>,
    /// How often somebody wanted Nook to [look again](Accounts::look_again_in_time).
    wanted: AtomicU64,
    /// Held by the only thread that looks.
    looking: Mutex<()>,
    /// Up to which of `wanted` the last look counts, and why it failed, if it did.
    looked: watch::Sender<(u64, Option<String>)>,
}

type Uses = Vec<(AccountKey, Purpose)>;

/// What an account is used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Purpose {
    /// An agent works with it, so it cannot be removed.
    Work,
    /// The agent is asked something, which can be given up.
    Question,
    /// It is being added or removed.
    Change,
}

/// An account that is in use until this is dropped.
#[derive(Debug)]
pub(crate) struct InUse {
    accounts: Accounts,
    own: (AccountKey, Purpose),
    /// What to record about the run. `None` for [`DEFAULT`].
    pub(crate) used: Option<AccountUsed>,
    /// `None` for [`DEFAULT`].
    pub(crate) home: Option<Home>,
    /// What the agent gets in its environment. It is empty for [`DEFAULT`].
    pub(crate) variables: BTreeMap<String, String>,
}

/// The home of an account that a person has added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Home {
    /// The agent may change what is in there.
    pub(crate) own: PathBuf,
    /// That of the account [`DEFAULT`], which is closed to the agent apart from what is shared.
    pub(crate) default: PathBuf,
    /// The names of what both homes have.
    pub(crate) shared: &'static [&'static str],
}

impl InUse {
    /// The variables of the user, before the `[env]` of a project, unless this is [`DEFAULT`],
    /// which is their own account.
    pub(crate) fn of_user(&self) -> Option<&BTreeMap<OsString, OsString>> {
        let added = self.used.as_ref();
        added.map(|_| self.accounts.0.environment.variables())
    }
}

impl Drop for InUse {
    fn drop(&mut self) {
        let mut uses = self.accounts.uses();
        forget(&mut uses, self.own);
        self.accounts.show_uses(&uses);
    }
}

/// An account that is being added or removed until this is dropped. Clients see it then only if
/// it can be used, and otherwise as one that is left over.
#[derive(Debug)]
pub(crate) struct Changing {
    accounts: Accounts,
    key: AccountKey,
}

impl Drop for Changing {
    fn drop(&mut self) {
        let mut uses = self.accounts.uses();
        forget(&mut uses, (self.key, Purpose::Change));
        self.accounts.show(&uses);
    }
}

/// Takes one entry `own` out of `uses`.
fn forget(uses: &mut Uses, own: (AccountKey, Purpose)) {
    if let Some(index) = uses.iter().position(|it| *it == own) {
        uses.swap_remove(index);
    }
}

/// Which account an agent is to use.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Wanted<'a> {
    /// The one that the user has chosen, for a new conversation.
    Chosen,
    /// The one in which this conversation began.
    Of(&'a Conversation),
}

/// What is true of an account that a person has added.
#[derive(Debug)]
enum Standing<'a> {
    /// Agents can use it.
    Ready(&'a Entry),
    /// Somebody is removing it now. It stays if its agent cannot sign out, so nobody knows yet.
    BeingRemoved(&'a Entry),
    /// Its removal did not come to its end, and nobody is at it anymore.
    LeftOver,
    /// It is not in the file, or nothing brings it back.
    Gone,
}

impl<'a> Standing<'a> {
    /// That of the account `id` of `kind` in `file`, while it has these `uses`.
    fn of(file: &'a File, uses: &Uses, kind: Kind, id: AccountId) -> Self {
        let Some(entry) = file.there(kind, id) else {
            return Self::Gone;
        };
        let key = AccountKey { kind, id: Some(id) };
        match entry.unfinished {
            None => Self::Ready(entry),
            Some(_) if uses.contains(&(key, Purpose::Change)) => Self::BeingRemoved(entry),
            Some(_) => Self::LeftOver,
        }
    }
}

/// Why an agent cannot go on in a conversation because of its account, for people.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Obstacle {
    /// The account was removed, so it never can.
    Lasting(String),
    /// This variable decides about the login, and not the account with this name. It goes on once a
    /// person removes the variable, if it is still there and the account stays.
    Overridden {
        variable: &'static str,
        name: AccountName,
        is_being_removed: bool,
    },
    /// Nobody knows now whether it can, so the conversation is not lost.
    Now(String),
}

impl Accounts {
    /// The accounts in the data directory `nook`. `environment` is the one that the `[env]` of
    /// each project is applied to.
    #[must_use]
    pub fn new(nook: NookDir, environment: Environment) -> Self {
        let accounts = Self(Arc::new(Inner {
            nook,
            environment,
            uses: Mutex::default(),
            list: watch::Sender::default(),
            wanted: AtomicU64::default(),
            looking: Mutex::default(),
            looked: watch::Sender::default(),
        }));
        accounts.show(&accounts.uses());
        accounts
    }

    fn uses(&self) -> MutexGuard<'_, Uses> {
        // The list stays valid when a holder panics.
        self.0.uses.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What clients see, each time that it changes.
    pub(crate) fn watch(&self) -> watch::Receiver<AccountList> {
        self.0.list.subscribe()
    }

    fn load(&self) -> Result<File, Error> {
        File::load(&self.0.nook.accounts_file())
    }

    /// Changes the file, unless `change` fails, and tells the clients. The caller holds `uses`.
    fn change(
        &self,
        uses: &Uses,
        change: impl FnOnce(&mut File) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut file = self.load()?;
        change(&mut file)?;
        file.save(&self.0.nook.accounts_file())?;
        self.show(uses);
        Ok(())
    }

    /// Tells the clients what is in the file.
    fn show(&self, uses: &Uses) {
        let is_changing = |key| uses.contains(&(key, Purpose::Change));
        let read = self.load();
        let read = read.and_then(|file| AccountList::of_file(&file, is_changing));
        self.0.list.send_modify(|list| match read {
            Ok(accounts) => (list.accounts, list.problem) = (accounts, None),
            Err(error) => list.problem = Some(describe(&error)),
        });
        self.show_uses(uses);
    }

    /// Tells the clients how many agents use each account.
    fn show_uses(&self, uses: &Uses) {
        self.0.list.send_if_modified(|list| {
            let mut is_changed = false;
            for account in &mut list.accounts {
                let own = uses
                    .iter()
                    .filter(|it| **it == (account.key, Purpose::Work));
                let running = own.count();
                is_changed |= std::mem::replace(&mut account.running, running) != running;
            }
            is_changed
        });
    }

    /// The accounts now, after looking again for the variables that decide in place of the
    /// choice, and for the kinds that cannot tell their usage. This reads the settings of every
    /// project, so it blocks, for ever if one is on a disk that does not answer.
    ///
    /// # Errors
    ///
    /// Fails if the file of the accounts or the list of the projects cannot be read.
    fn look_again(&self) -> Result<AccountList, Error> {
        let all: Vec<_> = self.settings()?.collect();
        let (mut overrides, mut scripts, mut without_usage) = (Vec::new(), Vec::new(), Vec::new());
        for kind in Kind::all().filter(|kind| kind.login().is_some()) {
            // Every agent that would get the chosen account counts, also one that is not asked.
            let with_kind = all.iter().filter(|it| it.agents_of(kind).next().is_some());
            let with_kind: Vec<_> = with_kind.collect();
            overrides.extend(self.overrides(kind, &with_kind));
            scripts.extend(scripts_of(kind, &with_kind));
            if kind.usage().is_none() && !with_kind.is_empty() {
                without_usage.push(kind);
            }
        }
        self.show(&self.uses());
        self.0.list.send_modify(|list| {
            (list.overrides, list.scripts) = (overrides, scripts);
            list.without_usage = without_usage;
        });
        let list = self.0.list.borrow().clone();
        match list.problem {
            Some(problem) => Err(Error::other(problem)),
            None => Ok(list),
        }
    }

    /// The accounts after another look at the settings of the projects, or as they are known if that
    /// takes too long. Clients that watch the accounts see later what comes of it then.
    ///
    /// # Errors
    ///
    /// Fails as the look does.
    pub(crate) async fn look_again_in_time(&self) -> Result<AccountList, Error> {
        let mut looked = self.0.looked.subscribe();
        let wanted = self.0.wanted.fetch_add(1, Ordering::SeqCst) + 1;
        let this = self.clone();
        spawn_blocking(move || this.look_while_wanted());
        let look = looked.wait_for(|(last, _)| *last >= wanted);
        let failed = if let Ok(looked) = timeout(LOOK_LIMIT, look).await {
            // It fails only if the sender is gone, which `self` has.
            looked.ok().and_then(|looked| looked.1.clone())
        } else {
            tracing::warn!(
                "the settings of the projects could not be read within {LOOK_LIMIT:?}, so what is \
                 said about the accounts can be old"
            );
            None
        };
        let list = self.0.list.borrow().clone();
        match failed.or_else(|| list.problem.clone()) {
            Some(why) => Err(Error::other(why)),
            None => Ok(list),
        }
    }

    /// Looks until nobody has wanted another look since the last one began. While a thread does
    /// that, others return at once, so a disk that does not answer blocks only one.
    fn look_while_wanted(&self) {
        loop {
            let looking = match self.0.looking.try_lock() {
                Ok(looking) => looking,
                Err(TryLockError::Poisoned(left)) => left.into_inner(),
                // That one asks for `wanted` again after it has let go of the lock.
                Err(TryLockError::WouldBlock) => return,
            };
            let wanted = self.0.wanted.load(Ordering::SeqCst);
            let failed = self.look_again().err().map(|error| describe(&error));
            self.0.looked.send_replace((wanted, failed));
            drop(looking);
            if self.0.wanted.load(Ordering::SeqCst) == wanted {
                return;
            }
        }
    }

    /// What decides in place of the choice for the agents of `kind`, which the projects with these
    /// `settings` have. Each variable is there once for the login shell, which comes first, and
    /// once for the `[env]` of the projects.
    fn overrides(&self, kind: Kind, settings: &[&Settings]) -> Vec<Override> {
        let shell = &self.0.environment;
        let made = |variable, projects, is_from_shell| Override {
            kind,
            variable,
            projects,
            is_from_shell,
        };
        let mut overrides = Vec::new();
        if settings.is_empty() {
            let decides = decided_by(kind, shell).into_iter();
            overrides.extend(decides.map(|it| made(it.to_owned(), None, true)));
        }
        let from_shell = by_reason(settings, |it| it.shell_decides(kind, shell).into_iter());
        for (variable, projects) in from_shell {
            let only = (projects.len() < settings.len()).then_some(projects);
            overrides.push(made(variable, only, true));
        }
        let own = by_reason(settings, |it| {
            let own = Environment::from_iter(it.env.clone());
            decided_by(kind, &own).into_iter()
        });
        for (variable, projects) in own {
            overrides.push(made(variable, Some(projects), false));
        }
        overrides
    }

    /// The accounts after something has changed. That was done, so it is no failure if nobody can
    /// say now what decides in place of the choice.
    pub(crate) async fn after_change(&self) -> AccountList {
        self.look_again_in_time().await.unwrap_or_else(|error| {
            let error = describe(&error);
            tracing::warn!(
                error,
                "could not look for what decides about the login of agents"
            );
            self.0.list.borrow().clone()
        })
    }

    /// Gives an agent of `kind`, which is about to start in `environment`, the account that is
    /// `wanted`. It is in use until the returned value is dropped. If that account is just being
    /// removed, this waits until that is over, which is limited in time, and then does what is
    /// right by then.
    ///
    /// A variable of the user that decides about the login wins. A new conversation then has the
    /// account [`DEFAULT`], whose home Nook does not name.
    ///
    /// # Errors
    ///
    /// Fails, with a text for the user, if the account is not there or something else decides
    /// about the login of an agent that needs this account. No other account takes its place.
    pub(crate) async fn begin(
        &self,
        kind: Kind,
        wanted: Wanted<'_>,
        environment: &Environment,
    ) -> Result<InUse, Error> {
        let mut changes = self.watch();
        loop {
            changes.borrow_and_update();
            if let Some(in_use) = self.begin_now(kind, wanted, environment)? {
                return Ok(in_use);
            }
            // Whoever is at it tells the clients at the end. It fails only if the sender is gone,
            // which `self` has.
            let _ = changes.changed().await;
        }
    }

    /// Like [`Accounts::begin`], but returns `None` where that waits.
    fn begin_now(
        &self,
        kind: Kind,
        wanted: Wanted<'_>,
        environment: &Environment,
    ) -> Result<Option<InUse>, Error> {
        let in_use = self.uses();
        let used = match wanted {
            Wanted::Chosen if decided_by(kind, environment).is_some() => None,
            Wanted::Chosen => {
                let file = self.load()?;
                let named = file.named(kind)?.map(|it| it.id);
                match named.map(|id| Standing::of(&file, &in_use, kind, id)) {
                    Some(Standing::Ready(entry)) => Some(entry.into()),
                    Some(Standing::BeingRemoved(_)) => return Ok(None),
                    // The person wanted it gone, and sees that new agents use the default one.
                    Some(Standing::LeftOver | Standing::Gone) | None => None,
                }
            }
            Wanted::Of(conversation) => match &conversation.account {
                None => None,
                Some(account) => {
                    let file = self.load()?;
                    match Standing::of(&file, &in_use, kind, account.id) {
                        Standing::Ready(entry) => Some(entry.into()),
                        Standing::BeingRemoved(_) => return Ok(None),
                        Standing::LeftOver => return Err(Error::other(left_over(account))),
                        Standing::Gone => return Err(Error::other(lost(account))),
                    }
                }
            },
        };
        let taken = self.take(in_use, kind, used, Purpose::Work, environment);
        taken.map(Some)
    }

    /// How many follow the accounts. Whoever waits for one that is being removed does.
    #[cfg(test)]
    pub(crate) fn followers(&self) -> usize {
        self.0.list.receiver_count()
    }

    /// How many agents have an account now, or are about to start with one.
    #[cfg(test)]
    pub(crate) fn users(&self) -> usize {
        self.uses().len()
    }

    /// Gives an agent of `kind` that is only asked something the account `id`, as
    /// [`Accounts::begin`] does. It does not wait.
    pub(crate) fn begin_question(
        &self,
        kind: Kind,
        id: Option<AccountId>,
        environment: &Environment,
    ) -> Result<InUse, Error> {
        let in_use = self.uses();
        let used = id.map(|id| {
            let file = self.load()?;
            file.ready(kind, id).map(AccountUsed::from).ok_or_else(gone)
        });
        let used = used.transpose()?;
        self.take(in_use, kind, used, Purpose::Question, environment)
    }

    /// Opens the home of the account `used`, and notes in `in_use` that it is used now.
    fn take(
        &self,
        mut in_use: MutexGuard<'_, Uses>,
        kind: Kind,
        used: Option<AccountUsed>,
        purpose: Purpose,
        environment: &Environment,
    ) -> Result<InUse, Error> {
        let (mut home, mut variables) = (None, BTreeMap::new());
        if let Some(used) = &used {
            if let Some(variable) = decided_by(kind, environment) {
                return Err(Error::other(not_this(variable, &used.name)));
            }
            let id = Some(used.id);
            let (opened, variable) = self.open_home(AccountKey { kind, id }, environment)?;
            home = Some(opened);
            variables.extend([variable]);
        }
        let id = used.as_ref().map(|used| used.id);
        let own = (AccountKey { kind, id }, purpose);
        in_use.push(own);
        self.show_uses(&in_use);
        drop(in_use);
        Ok(InUse {
            accounts: self.clone(),
            own,
            used,
            home,
            variables,
        })
    }

    /// The home of the account `key` for an agent in `environment`, and the variable that names
    /// it, or a file in it, to the agent. The home then shares the settings that the user has by
    /// now.
    fn open_home(
        &self,
        key: AccountKey,
        environment: &Environment,
    ) -> Result<(Home, (String, String)), Error> {
        let (Some(login), Some(id)) = (key.kind.login(), key.id) else {
            return Err(gone());
        };
        let own = self.0.nook.account_home(id);
        let user = environment.variables().get(OsStr::new("HOME"));
        let user = user.map_or_default(PathBuf::from);
        let default = login.default.map_or_else(
            || user.join(key.kind.settings()),
            |dir| {
                let set = environment.variables().get(OsStr::new(dir.variable));
                dir.path(&user, set.map(AsRef::as_ref))
            },
        );
        share(login, &default, &own)?;
        let named = login
            .file
            .map_or_else(|| own.clone(), |file| own.join(file));
        let path = named.to_str().map(str::to_owned);
        let path = path.ok_or_else(|| Error::other(format!("{} is not UTF-8", own.display())))?;
        let home = Home {
            own,
            default,
            shared: login.shared,
        };
        Ok((home, (login.home.to_owned(), path)))
    }

    /// The account that an agent of `kind` needs which gets the one that is `wanted`, as far as
    /// that is known, also if it cannot be used, or not yet.
    pub(crate) fn needed(&self, kind: Kind, wanted: Wanted<'_>) -> Option<AccountUsed> {
        if let Wanted::Of(conversation) = wanted {
            return conversation.account.clone();
        }
        let uses = self.uses();
        let file = self.load().ok()?;
        let id = file.named(kind).ok()??.id;
        match Standing::of(&file, &uses, kind, id) {
            Standing::Ready(entry) | Standing::BeingRemoved(entry) => Some(entry.into()),
            Standing::LeftOver | Standing::Gone => None,
        }
    }

    /// Why an agent that starts in `environment` cannot go on in `conversation` because of its
    /// account, unless a person changes the settings: it was removed, or a variable decides about
    /// the login. An [`Obstacle::Now`] is none, because the start itself fails with that.
    pub(crate) fn lasting(
        &self,
        conversation: &Conversation,
        environment: &Environment,
    ) -> Option<Obstacle> {
        let obstacle = self.check_in(Some(conversation), environment).err();
        obstacle.filter(|obstacle| !matches!(obstacle, Obstacle::Now(_)))
    }

    /// Fails, with the reason, if an agent of a project with this `[env]` cannot go on in
    /// `conversation` because of its account. That it is just being removed is no reason, because
    /// the start waits for the end of that.
    pub(crate) fn check(
        &self,
        conversation: Option<&Conversation>,
        env: &BTreeMap<String, String>,
    ) -> Result<(), Obstacle> {
        self.check_in(conversation, &self.0.environment.with_overrides(env))
    }

    /// Like [`Accounts::check`], for an agent in `environment`. The account of a kind that Nook
    /// cannot resume is never the reason, and nothing has to wait for it.
    fn check_in(
        &self,
        conversation: Option<&Conversation>,
        environment: &Environment,
    ) -> Result<(), Obstacle> {
        let account = conversation.and_then(|it| Some((it.account.as_ref()?, it.kind?)));
        let account = account.filter(|(_, kind)| kind.resume().is_some());
        let Some((account, kind)) = account else {
            return Ok(());
        };
        let uses = self.uses();
        let file = self.load();
        let file = file.map_err(|error| Obstacle::Now(describe(&error)))?;
        let (there, is_being_removed) = match Standing::of(&file, &uses, kind, account.id) {
            Standing::Ready(entry) => (entry, false),
            Standing::BeingRemoved(entry) => (entry, true),
            Standing::LeftOver => return Err(Obstacle::Now(left_over(account))),
            Standing::Gone => return Err(Obstacle::Lasting(lost(account))),
        };
        match decided_by(kind, environment) {
            Some(variable) => Err(Obstacle::Overridden {
                variable,
                name: there.name.clone(),
                is_being_removed,
            }),
            None => Ok(()),
        }
    }

    /// Lets every new agent of a kind use the account `key`.
    pub(crate) fn choose(&self, key: AccountKey) -> Result<(), Error> {
        self.change(&self.uses(), |file| file.choose(key))
    }

    pub(crate) fn rename(&self, key: AccountKey, name: AccountName) -> Result<(), Error> {
        let id = own(key, "renamed")?;
        self.change(&self.uses(), |file| file.rename(key.kind, id, name))
    }

    /// Makes the home of a new account, in which nobody has signed in yet.
    fn begin_adding(&self, kind: Kind, name: AccountName) -> Result<Changing, Error> {
        if kind.login().is_none() {
            let title = kind.title();
            return Err(Error::other(format!(
                "Nook does not know how {title} keeps more than one login"
            )));
        }
        let id = crate::operation::random()
            .map_err(|error| Error::failed("could not make an ID for the account", error))?;
        let id = AccountId(u32::from_ne_bytes(id));
        let home = self.0.nook.account_home(id);
        // Nothing that is there already becomes the home of an account.
        if home.symlink_metadata().is_ok() {
            return Err(Error::other("the ID of the account is taken; try again"));
        }
        let key = AccountKey { kind, id: Some(id) };
        let changing = self.begin_change(key, |_, file| file.add(kind, id, name))?;
        if let Err(error) = private::create_dir(&home) {
            self.delete(key)?;
            let what = format!("could not create {}", home.display());
            return Err(Error::failed(what, error));
        }
        Ok(changing)
    }

    /// Changes the file for the account `key`, which is being added or removed from then on.
    fn begin_change(
        &self,
        key: AccountKey,
        change: impl FnOnce(&Uses, &mut File) -> Result<(), Error>,
    ) -> Result<Changing, Error> {
        let mut uses = self.uses();
        if uses.contains(&(key, Purpose::Change)) {
            return Err(Error::other("the account is being added or removed"));
        }
        uses.push((key, Purpose::Change));
        let changed = self.change(&uses, |file| change(&uses, file));
        // Dropping it locks them.
        drop(uses);
        let accounts = self.clone();
        let changing = Changing { accounts, key };
        changed.map(|()| changing)
    }

    /// Notes what is not over yet for the account `key`, or that it is there.
    fn mark(&self, key: AccountKey, unfinished: Option<Unfinished>) -> Result<(), Error> {
        let id = own(key, "changed")?;
        self.change(&self.uses(), |file| {
            file.entry(key.kind, id)?.unfinished = unfinished;
            Ok(())
        })
    }

    /// Keeps new agents from the account `key`, which is about to be removed. Returns also what
    /// was not over yet for it. Nobody signs out if `without_sign_out`, also not after a restart.
    fn begin_removal(
        &self,
        key: AccountKey,
        without_sign_out: bool,
    ) -> Result<(Changing, Option<Unfinished>), Error> {
        let id = own(key, "removed")?;
        let mut before = None;
        let changing = self.begin_change(key, |uses, file| {
            let entry = file.entry(key.kind, id)?;
            if uses.contains(&(key, Purpose::Work)) {
                return Err(Error::other(format!(
                    "an agent works with the account {:?}; it can be removed when that has ended",
                    entry.name.as_str()
                )));
            }
            before = entry.unfinished;
            entry.unfinished = Some(if without_sign_out {
                Unfinished::Deleting
            } else {
                before.unwrap_or(Unfinished::Removing)
            });
            Ok(())
        })?;
        Ok((changing, before))
    }

    /// Deletes the home of `key`, where nobody is signed in, and then forgets the account.
    fn delete(&self, key: AccountKey) -> Result<(), Error> {
        self.mark(key, Some(Unfinished::Deleting))?;
        let id = own(key, "removed")?;
        let home = self.0.nook.account_home(id);
        // It follows no link, so what the home shares stays.
        match fs::remove_dir_all(&home) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                let what = format!("could not delete {}", home.display());
                return Err(Error::failed(what, error));
            }
            _ => {}
        }
        self.change(&self.uses(), |file| {
            file.forget(id);
            Ok(())
        })
    }

    /// Completes once no question is asked with the account `key`.
    async fn wait_for_questions(&self, key: AccountKey) {
        while self.uses().contains(&(key, Purpose::Question)) {
            sleep(QUESTION_POLL).await;
        }
    }

    /// How the first agent of `kind` of each project is started, in the order in which the
    /// projects were added. A project whose settings cannot be read has none. Each is read only
    /// when it is its turn.
    ///
    /// # Errors
    ///
    /// Fails if the list of the projects cannot be read.
    pub(crate) fn programs(&self, kind: Kind) -> Result<impl Iterator<Item = Program>, Error> {
        self.first_agents(kind, move |agent| {
            // Until the first release, an agent without a kind counts too, but only if it
            // probably is of the one that was asked before there were kinds.
            let says_so = agent.kind.is_some() || kind == Kind::of_template();
            says_so && !is_in_worktree(&agent.command)
        })
    }

    /// How the program of `kind` itself is started, which signs in and out: as the first agent
    /// that runs it, and otherwise as the user has it. A command with another name can be a
    /// script that chooses the login itself, so that it would sign out of another one.
    ///
    /// # Errors
    ///
    /// Fails if the list of the projects cannot be read.
    fn own_program(&self, kind: Kind) -> Result<(String, Environment), Error> {
        let mut agents = self.first_agents(kind, move |agent| {
            is_program_of(kind, &agent.command) && !is_in_worktree(&agent.command)
        })?;
        Ok(agents.next().map_or_else(
            || (kind.program().to_owned(), self.0.environment.clone()),
            |first| (first.command, first.environment),
        ))
    }

    /// The same for the first agent of `kind` that `counts`.
    fn first_agents(
        &self,
        kind: Kind,
        counts: impl Fn(&Agent) -> bool,
    ) -> Result<impl Iterator<Item = Program>, Error> {
        Ok(self.settings()?.filter_map(move |settings| {
            let agent = settings.agents_of(kind).find(|agent| counts(agent))?;
            Some(Program {
                command: agent.command.clone(),
                environment: self.0.environment.with_overrides(&settings.env),
            })
        }))
    }

    /// The settings of each project that can be read, in the order in which the projects were
    /// added.
    fn settings(&self) -> Result<impl Iterator<Item = Settings>, Error> {
        let registry = Registry::load(&self.0.nook)?;
        let projects = registry.in_order_added().into_iter();
        Ok(projects.filter_map(move |project| {
            let (_, loaded) = load_project(&self.0.nook, &project.name).ok()?;
            Some(Settings {
                agents: loaded.config.agents,
                env: loaded.config.env,
                project: registry.label(&project),
            })
        }))
    }
}

/// How the first agent of a kind in a project is started.
#[derive(Debug)]
pub(crate) struct Program {
    pub(crate) command: String,
    /// The environment of the project.
    pub(crate) environment: Environment,
}

/// What the settings of a project say about its agents.
#[derive(Debug)]
struct Settings {
    agents: Vec<Agent>,
    /// The `[env]` of the project, which all of its agents get.
    env: BTreeMap<String, String>,
    /// What people call the project.
    project: String,
}

impl Settings {
    fn agents_of(&self, kind: Kind) -> impl Iterator<Item = &Agent> {
        let agents = self.agents.iter();
        agents.filter(move |agent| agent.probable_kind() == Some(kind))
    }

    /// The first variable of the login shell, whose environment is `shell`, that says with which
    /// login the agents of `kind` work. One that the `[env]` sets or empties does not count.
    fn shell_decides(&self, kind: Kind, shell: &Environment) -> Option<&'static str> {
        let mut variables = kind.login()?.variables();
        variables.find(|name| !self.env.contains_key(*name) && is_set(shell, name))
    }
}

/// The reasons that `of` finds in `settings`, each once, with every project that has it.
fn by_reason<'a, R: Iterator<Item = &'a str>>(
    settings: &[&'a Settings],
    of: impl Fn(&'a Settings) -> R,
) -> Vec<(String, Vec<String>)> {
    let mut found: Vec<(String, Vec<String>)> = Vec::new();
    for project in settings {
        for reason in of(project) {
            let name = &project.project;
            match found.iter_mut().find(|(known, _)| known == reason) {
                // Several agents of a project can have the same.
                Some((_, projects)) if projects.last() == Some(name) => {}
                Some((_, projects)) => projects.push(name.clone()),
                None => found.push((reason.to_owned(), vec![name.clone()])),
            }
        }
    }
    found
}

/// The commands of all agents of `kind` that may choose the login themselves.
fn scripts_of(kind: Kind, settings: &[&Settings]) -> impl Iterator<Item = Script> {
    let commands = by_reason(settings, |it| {
        let commands = it.agents_of(kind).map(|agent| agent.command.as_str());
        commands.filter(move |command| !is_program_of(kind, command))
    });
    commands.into_iter().map(move |(command, projects)| Script {
        kind,
        command,
        projects,
    })
}

/// Whether `command` has the name of the program of `kind`. If not, nobody knows what it does.
pub(crate) fn is_program_of(kind: Kind, command: &str) -> bool {
    Path::new(command).file_name() == Some(OsStr::new(kind.program()))
}

/// Whether `command` is a path in the worktree of a task, which means nothing outside of it.
fn is_in_worktree(command: &str) -> bool {
    command.contains('/') && !Path::new(command).is_absolute()
}

fn gone() -> Error {
    Error::other("the account is not there anymore")
}

/// The ID of `key`, or an error if it is that of [`DEFAULT`], which cannot be `changed`.
fn own(key: AccountKey, changed: &str) -> Result<AccountId, Error> {
    key.id.ok_or_else(|| {
        Error::other(format!(
            "the account {DEFAULT:?} cannot be {changed}, because it is the login that {} has \
             without Nook",
            key.kind.title()
        ))
    })
}

/// Why nobody can go on in a conversation of `account`, which is gone.
fn lost(account: &AccountUsed) -> String {
    let name = account.name.as_str();
    format!("its last conversation began in the account {name:?}, which was removed")
}

/// Why nobody can go on now in a conversation of `account`, whose removal was cut short.
fn left_over(account: &AccountUsed) -> String {
    format!(
        "its last conversation began in the account {:?}, whose removal did not come to its end; \
         it can only be removed",
        account.name.as_str()
    )
}

/// Why an agent cannot work with the account `name`.
pub(crate) fn not_this(variable: &str, name: &AccountName) -> String {
    format!(
        "it needs the account {:?}, but {variable} in its environment decides about the login",
        name.as_str()
    )
}

/// The first variable of `environment` that says with which login an agent of `kind` works, so
/// that Nook cannot choose one.
pub(crate) fn decided_by(kind: Kind, environment: &Environment) -> Option<&'static str> {
    let mut variables = kind.login()?.variables();
    variables.find(|name| is_set(environment, name))
}

/// Whether `environment` has a value for the variable `name`. An empty one is none.
fn is_set(environment: &Environment, name: &str) -> bool {
    let value = environment.variables().get(OsStr::new(name));
    value.is_some_and(|value| !value.is_empty())
}

/// Lets `home` share the settings of the user that are in `default` by now, with links. What
/// `home` has itself stays.
fn share(login: &Login, default: &Path, home: &Path) -> Result<(), Error> {
    if !home.is_dir() {
        return Err(Error::other(format!(
            "the home of the account is gone: {}",
            home.display()
        )));
    }
    for name in login.shared {
        let (from, to) = (default.join(name), home.join(name));
        // The agent finds out itself what is wrong with one that cannot be looked up.
        if from.try_exists().unwrap_or(true) && to.symlink_metadata().is_err() {
            let what = || format!("could not make the link {}", to.display());
            symlink(&from, &to).map_err(|error| Error::failed(what(), error))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
