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
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.meter.watchers.send_modify(|count| *count -= 1);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::future::pending;
    use std::sync::Arc;
    use std::time::{Duration, UNIX_EPOCH};

    use nook_agent::Kind;
    use serde_json::json;
    use tokio::time::{Instant, advance, sleep};

    use super::{
        Answer, Earlier, Finding, INTERVAL, Meter, Report, Usage, Watcher, keep_wanted, to_ask,
    };
    use crate::account::{AccountId, AccountKey, AccountList, AccountReport, Accounts, Override};
    use crate::environment::Environment;
    use crate::paths::NookDir;

    fn kind() -> Kind {
        Kind::of_template()
    }

    fn other_kind() -> Kind {
        Kind::all().find(|other| *other != kind()).unwrap()
    }

    /// Accounts that never change.
    fn no_accounts() -> Accounts {
        Accounts::new(NookDir::new("/nonexistent"), Environment::default())
    }

    /// How long the fake answer takes.
    const ANSWER: Duration = Duration::from_secs(5);

    async fn settle() {
        sleep(Duration::from_millis(1)).await;
    }

    /// Runs `client` beside a meter whose answers take [`ANSWER`], with the number of
    /// times that it has asked.
    async fn with_meter(client: impl AsyncFnOnce(&Arc<Meter>, &Cell<u32>)) {
        let meter = Arc::new(Meter::new([kind()]));
        let asked = Cell::new(0);
        let ask = || async {
            asked.set(asked.get() + 1);
            meter.set_asking(kind());
            sleep(ANSWER).await;
            Finding::NotUsed
        };
        tokio::select! {
            () = meter.run(kind(), true, ask) => {}
            () = client(&meter, &asked) => {}
        }
    }

    async fn answered(watcher: &mut Watcher) -> Usage {
        loop {
            let usage = watcher.next().await.0.remove(0);
            if usage.answer.is_some() && !usage.asking {
                return usage;
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_kind_that_does_not_answer_holds_no_other_up() {
        let (slow, quick) = (kind(), other_kind());
        let meter = Arc::new(Meter::new([slow, quick]));
        let asked = Cell::new(0);
        let never = || async {
            meter.set_asking(slow);
            pending().await
        };
        let at_once = || async {
            asked.set(asked.get() + 1);
            meter.set_asking(quick);
            Finding::Reported(report(true))
        };
        let client = async {
            let mut watcher = meter.watch(&no_accounts());
            settle().await;
            let (usages, _) = watcher.next().await;
            let waits = Usage {
                asking: true,
                ..Usage::unknown(slow)
            };
            assert_eq!(usages[0], waits);
            assert_eq!(usages[1].kind, quick);
            assert!(!usages[1].asking && usages[1].last_told().is_some());

            // The one that is still being asked does not wake the other.
            sleep(INTERVAL / 2).await;
            assert_eq!(asked.get(), 1);
            meter.refresh();
            settle().await;
            assert_eq!(asked.get(), 2);
        };
        tokio::select! {
            () = meter.run(slow, true, never) => {}
            () = meter.run(quick, true, at_once) => {}
            () = client => {}
        }
    }

    #[test]
    fn a_kind_is_used_once_it_is_asked_unless_no_agent_is_of_it() {
        let usage = |asking, answer: Option<Finding>| Usage {
            asking,
            answer: answer.map(|finding| Answer {
                at: UNIX_EPOCH,
                finding,
            }),
            ..Usage::unknown(kind())
        };
        assert!(!usage(false, None).is_used());
        assert!(usage(true, None).is_used());
        for asking in [false, true] {
            assert!(!usage(asking, Some(Finding::NotUsed)).is_used());
            assert!(usage(asking, Some(failed("busy"))).is_used());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn it_asks_once_for_several_clients_and_again_after_the_interval() {
        with_meter(async |meter, asked| {
            advance(INTERVAL * 3).await;
            settle().await;
            assert_eq!(asked.get(), 0, "nobody watches");

            let mut clients = [
                meter.watch(&no_accounts()),
                meter.watch(&no_accounts()),
                meter.watch(&no_accounts()),
            ];
            let first = answered(&mut clients[0]).await;
            assert_eq!(answered(&mut clients[1]).await, first);
            let mut late = meter.watch(&no_accounts());
            assert_eq!(answered(&mut late).await, first);
            assert_eq!(asked.get(), 1);

            sleep(INTERVAL / 2).await;
            assert_eq!(asked.get(), 1);
            sleep(INTERVAL / 2 + ANSWER).await;
            assert_eq!(asked.get(), 2);
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn it_stops_with_the_last_client_and_forgets_what_it_knew() {
        with_meter(async |meter, asked| {
            let (mut one, other) = (meter.watch(&no_accounts()), meter.watch(&no_accounts()));
            answered(&mut one).await;
            drop(one);
            sleep(INTERVAL + ANSWER * 2).await;
            assert_eq!(asked.get(), 2, "one client is left");
            drop(other);
            sleep(INTERVAL * 5).await;
            assert_eq!(asked.get(), 2);

            let mut next = meter.watch(&no_accounts());
            assert_eq!(next.next().await.0, [Usage::unknown(kind())]);
            answered(&mut next).await;
            assert_eq!(asked.get(), 3);
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_can_have_it_asked_but_not_twice_at_once_and_not_without_watching() {
        with_meter(async |meter, asked| {
            meter.refresh();
            let mut client = meter.watch(&no_accounts());
            assert_eq!(client.next().await.0, [Usage::unknown(kind())]);
            settle().await;
            meter.refresh();
            answered(&mut client).await;
            sleep(ANSWER * 3).await;
            assert_eq!(asked.get(), 1, "it was being asked already");

            meter.refresh();
            meter.refresh();
            settle().await;
            assert!(client.next().await.0[0].asking);
            sleep(ANSWER * 3).await;
            assert_eq!(asked.get(), 2);
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_nobody_waits_for_anymore_is_given_up() {
        let given_up = Cell::new(false);
        let meter = Arc::new(Meter::new([kind()]));
        let ask = || async {
            let _guard = OnDrop(&given_up);
            pending::<Finding>().await
        };
        let client = async {
            let client = meter.watch(&no_accounts());
            settle().await;
            assert!(!given_up.get());
            drop(client);
            settle().await;
            assert!(given_up.get());
        };
        tokio::select! {
            () = meter.run(kind(), true, ask) => {}
            () = client => {}
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_account_that_is_not_chosen_is_asked_only_when_a_client_wants_it() {
        let meter = Arc::new(Meter::new([kind()]));
        let asked = Cell::new(0);
        let ask = || async {
            asked.set(asked.get() + 1);
            Finding::Reported(report(true))
        };
        let client = async {
            let mut watcher = meter.watch(&no_accounts());
            sleep(INTERVAL * 3).await;
            assert_eq!(asked.get(), 0);
            assert_eq!(watcher.next().await.0, [Usage::unknown(kind())]);
            for times in 1..3 {
                meter.refresh();
                sleep(INTERVAL * 3).await;
                assert_eq!(asked.get(), times);
                assert!(watcher.next().await.0[0].last_told().is_some());
            }
        };
        tokio::select! {
            () = meter.run(kind(), false, ask) => {}
            () = client => {}
        }
    }

    #[tokio::test]
    async fn only_an_account_that_is_gone_or_no_longer_chosen_is_not_asked_anymore() {
        let key = |id: &str| AccountKey {
            kind: kind(),
            id: Some(AccountId::try_from(id.to_owned()).unwrap()),
        };
        let (stays, gone, other) = (key("0000000a"), key("0000000b"), key("0000000c"));
        let (tasks, mut runs): (Vec<_>, Vec<_>) = [(stays, true), (gone, false), (other, true)]
            .map(|asked| {
                let task = tokio::spawn(pending::<()>());
                let run = (asked, task.abort_handle());
                (task, run)
            })
            .into_iter()
            .unzip();

        keep_wanted(&mut runs, &[(stays, true), (other, false)]);

        let left: Vec<_> = runs.iter().map(|(asked, _)| *asked).collect();
        assert_eq!(left, [(stays, true)]);
        settle().await;
        let ended: Vec<_> = tasks
            .iter()
            .map(tokio::task::JoinHandle::is_finished)
            .collect();
        assert_eq!(ended, [false, true, true]);
        tasks[0].abort();
    }

    #[test]
    fn what_is_known_of_an_account_stays_while_others_come_and_go() {
        let id = |id: &str| AccountId::try_from(id.to_owned()).unwrap();
        let of = |id| AccountKey {
            kind: kind(),
            id: Some(id),
        };
        let (default, work) = (AccountKey::from(kind()), of(id("0000000a")));
        let own = of(id("0000000b"));
        let meter = Meter::new([default, work]);
        meter.answer(work, Finding::Reported(report(true)));
        let known = meter.usages.borrow()[1].clone();
        let mut seen = meter.usages.subscribe();

        meter.keep(&[(default, true), (work, false)]);
        assert!(!seen.has_changed().unwrap(), "there is nothing new");

        meter.keep(&[(work, true), (own, false)]);
        assert!(seen.has_changed().unwrap());
        assert_eq!(*seen.borrow_and_update(), [known, Usage::unknown(own)]);
    }

    #[test]
    fn each_account_is_asked_if_its_kind_can_tell_and_a_kind_without_a_list_once() {
        let id = Some(AccountId::try_from("0000000a".to_owned()).unwrap());
        let work = AccountKey { kind: kind(), id };
        let account = |key, is_chosen| AccountReport {
            key,
            name: "a name".to_owned(),
            is_chosen,
            running: 0,
            is_left_over: false,
        };
        let id = Some(AccountId::try_from("0000000b".to_owned()).unwrap());
        let left = AccountReport {
            is_left_over: true,
            ..account(AccountKey { kind: kind(), id }, false)
        };
        let accounts = vec![account(kind().into(), false), account(work, true), left];
        let mut list = AccountList {
            accounts,
            ..AccountList::default()
        };
        let others = Kind::all().filter(|it| *it != kind() && it.usage().is_some());
        let others = others.map(|kind| (AccountKey::from(kind), true));
        let mut expected = vec![(kind().into(), false), (work, true)];
        expected.extend(others);

        // The kinds have an order of their own.
        let to_ask = |list: &AccountList| {
            let mut asked = to_ask(list);
            asked.sort_by_key(|(key, _)| key.kind != kind());
            asked
        };
        assert_eq!(to_ask(&list), expected);

        // Where a variable decides, new agents have the login that they find by themselves.
        let decided = |kind| Override {
            kind,
            variable: "A_KEY".to_owned(),
            projects: None,
            is_from_shell: true,
        };
        let other = Kind::all().find(|it| *it != kind()).unwrap();
        list.overrides = vec![decided(other)];
        assert_eq!(to_ask(&list), expected);
        list.overrides.push(decided(kind()));
        expected[0].1 = true;
        assert_eq!(to_ask(&list), expected);
        list.accounts[1].is_chosen = false;
        expected[1].1 = false;
        assert_eq!(to_ask(&list), expected);
    }

    fn report(credits: bool) -> Report {
        Report {
            limits: Vec::new(),
            credits: Some(credits),
        }
    }

    fn failed(reason: &str) -> Finding {
        Finding::Unavailable {
            reason: reason.to_owned(),
            earlier: None,
        }
    }

    /// What a client sees of these findings, one after the other, and how long it was
    /// from each answer until the agent was asked again.
    async fn after(findings: Vec<Finding>) -> (Vec<Answer>, Vec<Duration>) {
        let count = findings.len();
        let left = RefCell::new(findings.into_iter());
        let (answered_at, pauses) = (Cell::new(None), RefCell::new(Vec::new()));
        let meter = Arc::new(Meter::new([kind()]));
        let ask = || async {
            if let Some(before) = answered_at.get() {
                pauses.borrow_mut().push(Instant::now() - before);
            }
            meter.set_asking(kind());
            sleep(ANSWER).await;
            let next = left.borrow_mut().next();
            let Some(finding) = next else {
                return pending().await;
            };
            answered_at.set(Some(Instant::now()));
            finding
        };
        let client = async {
            let mut watcher = meter.watch(&no_accounts());
            let mut seen = Vec::new();
            while seen.len() < count {
                seen.extend(answered(&mut watcher).await.answer);
            }
            while pauses.borrow().len() < count {
                sleep(Duration::from_secs(1)).await;
            }
            seen
        };
        let seen = tokio::select! {
            () = meter.run(kind(), true, ask) => unreachable!(),
            seen = client => seen,
        };
        (seen, pauses.into_inner())
    }

    #[tokio::test(start_paused = true)]
    async fn after_a_failure_it_asks_again_sooner_but_less_and_less_often() {
        let mut findings = vec![failed("busy"); 6];
        findings.push(Finding::Reported(report(true)));
        findings.push(failed("busy"));
        findings.push(Finding::NotUsed);

        let (_, pauses) = after(findings).await;

        let minutes: Vec<u64> = pauses.iter().map(|pause| pause.as_secs() / 60).collect();
        assert_eq!(minutes, [1, 2, 4, 5, 5, 5, 5, 1, 5]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failure_keeps_the_numbers_from_before_until_there_are_others() {
        let findings = vec![
            failed("first"),
            Finding::Reported(report(true)),
            failed("second"),
            failed("third"),
            Finding::Reported(report(false)),
            failed("fourth"),
            Finding::NotUsed,
            failed("fifth"),
        ];

        let (seen, _) = after(findings).await;

        let told = |index: usize, credits| {
            Some(Earlier {
                at: seen[index].at,
                report: report(credits),
            })
        };
        let kept: Vec<_> = seen
            .iter()
            .filter_map(|answer| match &answer.finding {
                Finding::Unavailable { reason, earlier } => Some((&**reason, earlier.clone())),
                _ => None,
            })
            .collect();
        let expected = [
            ("first", None),
            ("second", told(1, true)),
            ("third", told(1, true)),
            ("fourth", told(4, false)),
            ("fifth", None),
        ];
        assert_eq!(kept, expected);
    }

    #[test]
    fn numbers_are_true_for_half_an_hour_also_after_a_failure() {
        const MINUTE: Duration = Duration::from_mins(1);
        let told = UNIX_EPOCH + Duration::from_hours(500_000);
        let answer = |at, finding| Usage {
            answer: Some(Answer { at, finding }),
            ..Usage::unknown(kind())
        };
        let expected = report(true);
        let failure = Finding::Unavailable {
            reason: "busy".to_owned(),
            earlier: Some(Earlier {
                at: told,
                report: report(true),
            }),
        };
        for usage in [
            answer(told, Finding::Reported(report(true))),
            answer(told + MINUTE * 29, failure),
        ] {
            let numbers = Some((told, &expected));
            assert_eq!(usage.numbers(told + MINUTE * 30 - ANSWER), numbers);
            assert_eq!(usage.numbers(told + MINUTE * 30), None);
            assert_eq!(usage.numbers(told - MINUTE), numbers, "the clock went back");
        }
    }

    #[test]
    fn a_failure_is_written_as_before_unless_there_are_earlier_numbers() {
        let usage = |earlier| Usage {
            answer: Some(Answer {
                at: UNIX_EPOCH + Duration::from_secs(9),
                finding: Finding::Unavailable {
                    reason: "busy".to_owned(),
                    earlier,
                },
            }),
            ..Usage::unknown(kind())
        };
        let without = json!({
            "kind": kind().name(),
            "asking": false,
            "answer": { "at_ms": 9000, "finding": "unavailable", "reason": "busy" },
        });
        let mut with = without.clone();
        with["answer"]["earlier"] = json!({
            "at_ms": 5000,
            "report": { "limits": [], "credits": true },
        });
        let earlier = Earlier {
            at: UNIX_EPOCH + Duration::from_secs(5),
            report: report(true),
        };
        for (usage, json) in [(usage(None), without), (usage(Some(earlier)), with)] {
            assert_eq!(serde_json::to_value(&usage).unwrap(), json);
            assert_eq!(serde_json::from_value::<Usage>(json).unwrap(), usage);
        }
    }

    struct OnDrop<'a>(&'a Cell<bool>);

    impl Drop for OnDrop<'_> {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
}
