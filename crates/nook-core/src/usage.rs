//! How much of the plan of Claude Code is used.
//!
//! Claude Code itself is asked, see `usage/claude.rs`. Nook never reads its login and
//! never calls the API of Anthropic, whose terms do not let other products use these
//! credentials.
//!
//! The [`Meter`] asks only while a client watches: when the first one comes, once per
//! [`INTERVAL`], and when a client wants it. All clients get the same answers, and
//! nothing is kept once the last one has left.

mod claude;

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::time::sleep;

pub(crate) use claude::Claude;

use crate::event::unix_millis;

/// How long to wait after an answer before Claude Code is asked again.
pub(crate) const INTERVAL: Duration = Duration::from_mins(5);

/// From which share on a limit is near, in percent.
const NEAR: u32 = 80;

/// What is known of the usage now.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// Whether Claude Code is being asked.
    pub asking: bool,
    /// What came of the last time it was asked, or `None` before the first answer.
    pub answer: Option<Answer>,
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
    /// Claude Code told it.
    Reported(Report),
    /// It could not be found out.
    Unavailable {
        /// Why, in a sentence for a person.
        reason: String,
    },
    /// No agent of any project runs Claude Code, so nothing was asked.
    NotUsed,
}

/// What Claude Code told. Its texts have no control characters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// The limits of the plan, in the order of Claude Code.
    pub limits: Vec<Limit>,
    /// Whether credits pay for what goes over the limits, or `None` if the plan has no
    /// credits.
    pub credits: Option<bool>,
}

/// One limit of the plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limit {
    /// Which one it is.
    pub kind: LimitKind,
    /// What it is called, such as `week (Fable)`.
    pub name: String,
    /// The share that is used.
    pub percent: u32,
    /// When it starts again from 0, if that is known.
    #[serde(rename = "resets_at_ms", with = "maybe_unix_millis")]
    pub resets_at: Option<SystemTime>,
    /// Whether it is the one to show if there is room for only one.
    pub is_active: bool,
    /// Whether the user should notice it.
    pub is_near: bool,
}

impl Limit {
    /// Whether its window has ended by `now`, so that [`Limit::percent`] is old.
    #[must_use]
    pub fn is_over(&self, now: SystemTime) -> bool {
        self.resets_at.is_some_and(|at| at <= now)
    }
}

/// The limits that Nook tells apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitKind {
    /// That of 5 hours.
    FiveHours,
    /// That of a week, for all models.
    Week,
    /// Any other, also one that Nook does not know.
    Other,
}

/// Stores a time that may be missing like [`unix_millis`].
mod maybe_unix_millis {
    use std::time::SystemTime;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use crate::event::{from_millis, to_millis};

    #[expect(clippy::ref_option, reason = "serde calls it with a reference")]
    pub(super) fn serialize<S: Serializer>(
        time: &Option<SystemTime>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        time.map(to_millis).serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<SystemTime>, D::Error> {
        Ok(Option::<i64>::deserialize(deserializer)?.map(from_millis))
    }
}

/// Finds out the usage while a client watches it.
#[derive(Debug, Default)]
pub(crate) struct Meter {
    usage: watch::Sender<Usage>,
    /// How many clients watch.
    watchers: watch::Sender<usize>,
}

impl Meter {
    /// Watches the usage until the returned value is dropped.
    pub(crate) fn watch(self: &Arc<Self>) -> Watcher {
        self.watchers.send_modify(|count| *count += 1);
        let mut usage = self.usage.subscribe();
        usage.mark_changed();
        Watcher {
            usage,
            meter: Arc::clone(self),
        }
    }

    /// Asks now, unless that is going on or no client watches.
    pub(crate) fn refresh(&self) {
        if *self.watchers.borrow() > 0 {
            self.set_asking();
        }
    }

    /// Calls `ask` while a client watches, with `interval` after each answer. It is
    /// dropped when the last client leaves. Never returns.
    pub(crate) async fn run<A: Future<Output = Finding>>(
        &self,
        ask: impl Fn() -> A,
        interval: Duration,
    ) {
        loop {
            self.wait_for_watchers(true).await;
            let asking = async {
                loop {
                    self.set_asking();
                    let finding = ask().await;
                    let at = SystemTime::now();
                    self.usage.send_replace(Usage {
                        asking: false,
                        answer: Some(Answer { at, finding }),
                    });
                    tokio::select! {
                        () = sleep(interval) => {}
                        () = self.wait_until_asking() => {}
                    }
                }
            };
            tokio::select! {
                () = asking => {}
                () = self.wait_for_watchers(false) => {}
            }
            // The next client would take it for what is true then.
            self.usage.send_replace(Usage::default());
        }
    }

    /// Says that Claude Code is being asked, which also wakes the one that asks.
    fn set_asking(&self) {
        self.usage
            .send_if_modified(|usage| !std::mem::replace(&mut usage.asking, true));
    }

    async fn wait_until_asking(&self) {
        let mut usage = self.usage.subscribe();
        // It fails only if the sender is gone, which `self` has.
        let _ = usage.wait_for(|usage| usage.asking).await;
    }

    /// Waits until there are clients that watch, or until there are none.
    async fn wait_for_watchers(&self, some: bool) {
        let mut watchers = self.watchers.subscribe();
        // It fails only if the sender is gone, which `self` has.
        let _ = watchers.wait_for(|&count| (count > 0) == some).await;
    }
}

/// A client that watches the usage.
#[derive(Debug)]
pub struct Watcher {
    usage: watch::Receiver<Usage>,
    meter: Arc<Meter>,
}

impl Watcher {
    /// The usage as it is now, and then each time that it has changed.
    pub(crate) async fn next(&mut self) -> Usage {
        // It fails only if the sender is gone, which `self` has.
        let _ = self.usage.changed().await;
        self.usage.borrow_and_update().clone()
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.meter.watchers.send_modify(|count| *count -= 1);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::future::pending;
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::time::{advance, sleep};

    use super::{Finding, INTERVAL, Meter, Usage, Watcher};

    /// How long the fake answer takes.
    const ANSWER: Duration = Duration::from_secs(5);

    async fn settle() {
        sleep(Duration::from_millis(1)).await;
    }

    /// Runs `client` beside a meter whose answers take [`ANSWER`], with the number of
    /// times that it has asked.
    async fn with_meter(client: impl AsyncFnOnce(&Arc<Meter>, &Cell<u32>)) {
        let meter = Arc::new(Meter::default());
        let asked = Cell::new(0);
        let ask = || async {
            asked.set(asked.get() + 1);
            sleep(ANSWER).await;
            Finding::NotUsed
        };
        tokio::select! {
            () = meter.run(ask, INTERVAL) => {}
            () = client(&meter, &asked) => {}
        }
    }

    async fn answered(watcher: &mut Watcher) -> Usage {
        loop {
            let usage = watcher.next().await;
            if usage.answer.is_some() && !usage.asking {
                return usage;
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn it_asks_once_for_several_clients_and_again_after_the_interval() {
        with_meter(async |meter, asked| {
            advance(INTERVAL * 3).await;
            settle().await;
            assert_eq!(asked.get(), 0, "nobody watches");

            let mut clients = [meter.watch(), meter.watch(), meter.watch()];
            let first = answered(&mut clients[0]).await;
            assert_eq!(answered(&mut clients[1]).await, first);
            let mut late = meter.watch();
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
            let (mut one, other) = (meter.watch(), meter.watch());
            answered(&mut one).await;
            drop(one);
            sleep(INTERVAL + ANSWER * 2).await;
            assert_eq!(asked.get(), 2, "one client is left");
            drop(other);
            sleep(INTERVAL * 5).await;
            assert_eq!(asked.get(), 2);

            let mut next = meter.watch();
            assert_eq!(next.next().await.answer, None);
            answered(&mut next).await;
            assert_eq!(asked.get(), 3);
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_can_have_it_asked_but_not_twice_at_once_and_not_without_watching() {
        with_meter(async |meter, asked| {
            meter.refresh();
            let mut client = meter.watch();
            settle().await;
            meter.refresh();
            answered(&mut client).await;
            sleep(ANSWER * 3).await;
            assert_eq!(asked.get(), 1, "it was being asked already");

            meter.refresh();
            meter.refresh();
            settle().await;
            assert!(client.next().await.asking);
            sleep(ANSWER * 3).await;
            assert_eq!(asked.get(), 2);
        })
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_that_nobody_waits_for_anymore_is_given_up() {
        let given_up = Cell::new(false);
        let meter = Arc::new(Meter::default());
        let ask = || async {
            let _guard = OnDrop(&given_up);
            pending::<Finding>().await
        };
        let client = async {
            let client = meter.watch();
            settle().await;
            assert!(!given_up.get());
            drop(client);
            settle().await;
            assert!(given_up.get());
        };
        tokio::select! {
            () = meter.run(ask, INTERVAL) => {}
            () = client => {}
        }
    }

    struct OnDrop<'a>(&'a Cell<bool>);

    impl Drop for OnDrop<'_> {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
}
