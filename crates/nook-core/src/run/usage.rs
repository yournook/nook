//! How much of the plan of an agent is used.
//!
//! The agent itself is asked. nook never reads its login and never calls the API of its maker,
//! whose terms may not let other products use these credentials.
//!
//! The [`Meter`] asks only while a client watches, and about an account that new agents do not use
//! only when a client wants it, because every question starts an agent.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use nook_agent::Kind;
use tokio::sync::watch;
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::sleep;

use crate::run::account::{AccountKey, AccountList, AccountReport, Accounts};

pub use nook_protocol::usage::*;

pub(crate) use ask::Asker;

mod ask;

const INTERVAL: Duration = Duration::from_mins(5);

/// Each failure that follows doubles it, up to [`INTERVAL`].
const FIRST_RETRY: Duration = Duration::from_mins(1);

fn keep_wanted(runs: &mut Vec<((AccountKey, bool), AbortHandle)>, wanted: &[(AccountKey, bool)]) {
    for (_, run) in runs.extract_if(.., |(asked, _)| !wanted.contains(asked)) {
        run.abort();
    }
}

#[derive(Debug)]
pub(crate) struct Meter {
    /// Always in the same order.
    usages: watch::Sender<Vec<Usage>>,
    watchers: watch::Sender<usize>,
}

impl Meter {
    pub(crate) fn new<K: Into<AccountKey>>(accounts: impl IntoIterator<Item = K>) -> Self {
        Self {
            usages: watch::Sender::new(accounts.into_iter().map(Usage::unknown).collect()),
            watchers: watch::Sender::default(),
        }
    }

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

    /// Never returns. Dropping it kills the agents that are being asked.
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

    pub(crate) fn refresh(&self) {
        if *self.watchers.borrow() > 0 {
            let keys: Vec<_> = self.usages.borrow().iter().map(Usage::key).collect();
            for key in keys {
                self.set_asking(key);
            }
        }
    }

    /// `change` says whether it has changed the usage.
    fn change(&self, key: AccountKey, change: impl FnOnce(&mut Usage) -> bool) {
        self.usages.send_if_modified(|usages| {
            let mut usages = usages.iter_mut();
            usages.find(|usage| usage.key() == key).is_some_and(change)
        });
    }

    /// `ask` calls [`Meter::set_asking`] itself once it knows that there is something to ask, and
    /// is dropped when the last client leaves. Never returns.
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

    /// A failure keeps the numbers from before it.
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

    /// This also wakes the one that asks.
    pub(crate) fn set_asking(&self, account: impl Into<AccountKey>) {
        self.change(account.into(), |usage| {
            !std::mem::replace(&mut usage.asking, true)
        });
    }

    async fn wait_until_asking(&self, key: AccountKey) {
        let mut usages = self.usages.subscribe();
        let is_asked = |usage: &Usage| usage.key() == key && usage.asking;
        let _ = usages.wait_for(|all| all.iter().any(is_asked)).await;
    }

    async fn wait_for_watchers(&self, some: bool) {
        let mut watchers = self.watchers.subscribe();
        let _ = watchers.wait_for(|&count| (count > 0) == some).await;
    }
}

/// The usable accounts in `list` whose agent can tell its usage, each with whether new agents use
/// it. A kind with only one account has the one that its agent finds by itself.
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

fn pause_after(failures: u32) -> Duration {
    match failures {
        0 => INTERVAL,
        _ => INTERVAL.min(FIRST_RETRY.saturating_mul(2_u32.saturating_pow(failures - 1))),
    }
}

#[derive(Debug)]
pub struct Watcher {
    usages: watch::Receiver<Vec<Usage>>,
    accounts: watch::Receiver<AccountList>,
    meter: Arc<Meter>,
}

impl Watcher {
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
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.meter.watchers.send_modify(|count| *count -= 1);
    }
}

#[cfg(test)]
mod tests;
