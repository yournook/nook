//! How much of the plan of an agent is used.
//!
//! The agent itself is asked, see `usage/ask.rs`, in the way that the adapter of its kind
//! knows. Nook never reads its login and never calls the API of its maker, whose terms may
//! not let other products use these credentials.
//!
//! The [`Meter`] asks only while a client watches: when the first one comes, once per
//! [`INTERVAL`], and when a client wants it. After a failure it asks again sooner, see
//! [`pause_after`]. All clients get the same answers, and nothing is kept once the last
//! one has left. Each account of each kind of agent is asked on its own, so none waits for
//! another. One that new agents do not use is asked only when a client wants it, because every
//! question starts an agent.

mod ask;

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use nook_agent::Kind;
pub use nook_agent::{Limit, LimitKind, ReachedLimit, Report};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::sleep;

pub(crate) use ask::Asker;

use crate::account::{AccountId, AccountKey, AccountList, AccountReport, Accounts};
use crate::event::unix_millis;

/// How long to wait after an answer before the agent is asked again.
const INTERVAL: Duration = Duration::from_mins(5);

/// The same after a first failure. Each one that follows doubles it, up to [`INTERVAL`].
const FIRST_RETRY: Duration = Duration::from_mins(1);

/// For how long numbers are shown. Several agents can use up much of the 5 hours in this
/// time, but a few failures in a row do not take the numbers away.
const TRUE_FOR: Duration = Duration::from_mins(30);

/// What is known of the usage of one kind of agent now, for a client that sent
/// [`Request::WatchUsage`](crate::protocol::Request::WatchUsage).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// The kind of the agent. Every account of a kind has a plan of its own.
    pub kind: Kind,
    /// The account, or `None` for the one that every agent finds by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<AccountId>,
    /// Whether an agent is being asked. Before the first answer, this is `true` only once
    /// one that can tell it was found.
    pub asking: bool,
    /// What came of the last time it was asked, or `None` before the first answer.
    pub answer: Option<Answer>,
}

impl Usage {
    /// The usage of an account before anybody has looked for an agent to ask.
    #[must_use]
    pub fn unknown(account: impl Into<AccountKey>) -> Self {
        let AccountKey { kind, id } = account.into();
        Self {
            kind,
            account: id,
            asking: false,
            answer: None,
        }
    }

    /// The account that it is about.
    #[must_use]
    pub fn key(&self) -> AccountKey {
        AccountKey {
            kind: self.kind,
            id: self.account,
        }
    }

    /// Whether a project has an agent that is asked, as far as is known.
    #[must_use]
    pub fn is_used(&self) -> bool {
        match &self.answer {
            None => self.asking,
            Some(answer) => answer.finding != Finding::NotUsed,
        }
    }

    /// The last numbers and when the agent told them, unless they are too old by `now`
    /// to be true.
    #[must_use]
    pub fn numbers(&self, now: SystemTime) -> Option<(SystemTime, &Report)> {
        // If the clock was set back, nobody knows how old they are.
        self.last_told()
            .filter(|(at, _)| now.duration_since(*at).unwrap_or_default() < TRUE_FOR)
    }

    /// The last numbers, however old they are.
    fn last_told(&self) -> Option<(SystemTime, &Report)> {
        let Answer { at, finding } = self.answer.as_ref()?;
        match finding {
            Finding::Reported(report) => Some((*at, report)),
            Finding::Unavailable { earlier, .. } => {
                let Earlier { at, report } = earlier.as_ref()?;
                Some((*at, report))
            }
            Finding::NotUsed => None,
        }
    }
}

/// What came of asking once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// When that was.
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    /// What came of it.
    #[serde(flatten)]
    pub finding: Finding,
}

/// What an [`Answer`] says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "finding", rename_all = "snake_case")]
pub enum Finding {
    /// The agent told it.
    Reported(Report),
    /// It could not be found out.
    Unavailable {
        /// Why, in a sentence for a person.
        reason: String,
        /// What the agent told the last time before that, if it did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        earlier: Option<Earlier>,
    },
    /// No project has an agent of this kind that can tell it, so nothing was asked.
    NotUsed,
}

/// The numbers from before a failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Earlier {
    /// When the agent told them.
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    /// What it told.
    pub report: Report,
}

/// Ends the `runs` for accounts that are not `wanted` anymore. The others go on, so what they are
/// asking is not lost.
fn keep_wanted(runs: &mut Vec<((AccountKey, bool), AbortHandle)>, wanted: &[(AccountKey, bool)]) {
    for (_, run) in runs.extract_if(.., |(asked, _)| !wanted.contains(asked)) {
        run.abort();
    }
}

/// Finds out the usage while a client watches it.
#[derive(Debug)]
pub(crate) struct Meter {
    /// One for each account of each kind of agent, always in the same order.
    usages: watch::Sender<Vec<Usage>>,
    /// How many clients watch.
    watchers: watch::Sender<usize>,
}

impl Meter {
    /// A meter for these accounts. Each of them needs its own [`Meter::run`].
    pub(crate) fn new<K: Into<AccountKey>>(accounts: impl IntoIterator<Item = K>) -> Self {
        Self {
            usages: watch::Sender::new(accounts.into_iter().map(Usage::unknown).collect()),
            watchers: watch::Sender::default(),
        }
    }

    /// Changes which `accounts` there are. What is known of one that was there stays.
    fn keep(&self, accounts: &[(AccountKey, bool)]) {
        self.usages.send_if_modified(|usages| {
            let of = |(key, _): &(AccountKey, bool)| {
                let known = usages.iter().find(|usage| usage.key() == *key);
                known.cloned().unwrap_or_else(|| Usage::unknown(*key))
            };
            let kept: Vec<_> = accounts.iter().map(of).collect();
            let is_changed = *usages != kept;
            *usages = kept;
            is_changed
        });
    }

    /// Lets `asker` ask every account that there is, also after that has changed. Never returns.
    /// Dropping it kills the agents that are being asked.
    pub(crate) async fn run_all(self: Arc<Self>, asker: Asker) {
        let mut accounts = asker.accounts.watch();
        let mut tasks = JoinSet::new();
        let mut runs: Vec<((AccountKey, bool), AbortHandle)> = Vec::new();
        loop {
            let wanted = to_ask(&accounts.borrow_and_update());
            keep_wanted(&mut runs, &wanted);
            while tasks.try_join_next().is_some() {}
            self.keep(&wanted);
            for asked in wanted {
                if runs.iter().any(|(running, _)| *running == asked) {
                    continue;
                }
                let (meter, asker) = (Arc::clone(&self), asker.clone());
                let run = tasks.spawn(async move {
                    let (key, is_chosen) = asked;
                    let ask = || asker.ask(key, || meter.set_asking(key));
                    meter.run(key, is_chosen, ask).await;
                });
                runs.push((asked, run));
            }
            // It fails only if the sender is gone, which `asker` has.
            let _ = accounts.changed().await;
        }
    }

    /// Watches the usage and the `accounts` until the returned value is dropped.
    pub(crate) fn watch(self: &Arc<Self>, accounts: &Accounts) -> Watcher {
        self.watchers.send_modify(|count| *count += 1);
        let mut usages = self.usages.subscribe();
        usages.mark_changed();
        Watcher {
            usages,
            accounts: accounts.watch(),
            meter: Arc::clone(self),
        }
    }

    /// How many clients watch now.
    #[cfg(test)]
    pub(crate) fn watching(&self) -> usize {
        *self.watchers.borrow()
    }

    /// Asks every account now, unless that is going on or no client watches.
    pub(crate) fn refresh(&self) {
        if *self.watchers.borrow() > 0 {
            let keys: Vec<_> = self.usages.borrow().iter().map(Usage::key).collect();
            for key in keys {
                self.set_asking(key);
            }
        }
    }

    /// Lets `change` say whether it has changed the usage of the account `key`.
    fn change(&self, key: AccountKey, change: impl FnOnce(&mut Usage) -> bool) {
        self.usages.send_if_modified(|usages| {
            let mut usages = usages.iter_mut();
            usages.find(|usage| usage.key() == key).is_some_and(change)
        });
    }

    /// Calls `ask` for the usage of an account while a client watches: again and again if it
    /// `is_chosen` for new agents, and only when a client wants it if not. It calls
    /// [`Meter::set_asking`] itself once it knows that there is something to ask, and is
    /// dropped when the last client leaves. Never returns.
    pub(crate) async fn run<A: Future<Output = Finding>>(
        &self,
        account: impl Into<AccountKey>,
        is_chosen: bool,
        ask: impl Fn() -> A,
    ) {
        let key = account.into();
        loop {
            self.wait_for_watchers(true).await;
            let asking = async {
                if !is_chosen {
                    self.wait_until_asking(key).await;
                }
                let mut failures = 0;
                loop {
                    let finding = ask().await;
                    failures = match finding {
                        Finding::Unavailable { .. } => failures + 1,
                        Finding::Reported(_) | Finding::NotUsed => 0,
                    };
                    self.answer(key, finding);
                    tokio::select! {
                        () = sleep(pause_after(failures)), if is_chosen => {}
                        () = self.wait_until_asking(key) => {}
                    }
                }
            };
            tokio::select! {
                () = asking => {}
                () = self.wait_for_watchers(false) => {}
            }
            // The next client would take it for what is true then.
            self.change(key, |usage| {
                *usage = Usage::unknown(key);
                true
            });
        }
    }

    /// Says what came of asking the account `key`. A failure keeps the numbers from before it.
    fn answer(&self, key: AccountKey, mut finding: Finding) {
        self.change(key, |usage| {
            if let Finding::Unavailable { earlier, .. } = &mut finding {
                *earlier = usage.last_told().map(|(at, report)| Earlier {
                    at,
                    report: report.clone(),
                });
            }
            let at = SystemTime::now();
            *usage = Usage {
                answer: Some(Answer { at, finding }),
                ..Usage::unknown(key)
            };
            true
        });
    }

    /// Says that an agent of the account is being asked, which also wakes the one that asks.
    pub(crate) fn set_asking(&self, account: impl Into<AccountKey>) {
        self.change(account.into(), |usage| {
            !std::mem::replace(&mut usage.asking, true)
        });
    }

    async fn wait_until_asking(&self, key: AccountKey) {
        let mut usages = self.usages.subscribe();
        let is_asked = |usage: &Usage| usage.key() == key && usage.asking;
        // It fails only if the sender is gone, which `self` has.
        let _ = usages.wait_for(|all| all.iter().any(is_asked)).await;
    }

    /// Waits until there are clients that watch, or until there are none.
    async fn wait_for_watchers(&self, some: bool) {
        let mut watchers = self.watchers.subscribe();
        // It fails only if the sender is gone, which `self` has.
        let _ = watchers.wait_for(|&count| (count > 0) == some).await;
    }
}

/// The usable accounts in `list` whose agent can tell its usage, each with whether new agents use
/// it. A kind that can have only one account has the one that its agent finds by itself.
fn to_ask(list: &AccountList) -> Vec<(AccountKey, bool)> {
    let kinds = Kind::all().filter(|kind| kind.usage().is_some());
    let accounts = kinds.flat_map(|kind| {
        // Agents for which something else decides have the account that names no home.
        let is_decided = list.overrides.iter().any(|it| it.kind == kind);
        let is_used = move |it: &AccountReport| it.is_chosen || (is_decided && it.key.id.is_none());
        let accounts = list.usable(kind).map(move |it| (it.key, is_used(it)));
        let only = (list.of(kind).next().is_none()).then_some((kind.into(), true));
        accounts.chain(only)
    });
    accounts.collect()
}

/// How long to wait after the last of so many `failures` in a row: 1, 2, and 4 minutes,
/// and then as long as after an answer.
fn pause_after(failures: u32) -> Duration {
    match failures {
        0 => INTERVAL,
        _ => INTERVAL.min(FIRST_RETRY.saturating_mul(2_u32.saturating_pow(failures - 1))),
    }
}

/// A client that watches the usage.
#[derive(Debug)]
pub struct Watcher {
    usages: watch::Receiver<Vec<Usage>>,
    accounts: watch::Receiver<AccountList>,
    meter: Arc<Meter>,
}

impl Watcher {
    /// The usage of every account and the accounts as they are now, and then each time that
    /// something of this has changed.
    pub(crate) async fn next(&mut self) -> (Vec<Usage>, AccountList) {
        // The branch of a sender that is gone would be disabled. The daemon has both.
        tokio::select! {
            Ok(()) = self.usages.changed() => {}
            Ok(()) = self.accounts.changed() => {}
            else => {}
        }
        let accounts = self.accounts.borrow_and_update().clone();
        (self.usages.borrow_and_update().clone(), accounts)
    }

    /// What is known now of the accounts that new agents use.
    pub(crate) fn chosen(&self) -> Vec<Usage> {
        let chosen = to_ask(&self.accounts.borrow()).into_iter();
        let chosen = chosen.filter(|(_, is_chosen)| *is_chosen);
        let known = self.usages.borrow();
        let usages = chosen.map(|(key, _)| {
            let usage = known.iter().find(|usage| usage.key() == key);
            usage.cloned().unwrap_or_else(|| Usage::unknown(key))
        });
        usages.collect()
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.meter.watchers.send_modify(|count| *count -= 1);
    }
}

#[cfg(test)]
mod tests;
