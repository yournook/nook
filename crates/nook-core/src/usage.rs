//! How much of the plan of Claude Code is used.
//!
//! Claude Code itself is asked, see `usage/claude.rs`. Nook never reads its login and
//! never calls the API of Anthropic, whose terms do not let other products use these
//! credentials.
//!
//! The [`Meter`] asks only while a client watches: when the first one comes, once per
//! [`INTERVAL`], and when a client wants it. After a failure it asks again sooner, see
//! [`pause_after`]. All clients get the same answers, and nothing is kept once the last
//! one has left.

mod claude;
pub(crate) mod protocol;

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::time::sleep;

pub(crate) use claude::Claude;

use crate::event::unix_millis;

/// How long to wait after an answer before Claude Code is asked again.
const INTERVAL: Duration = Duration::from_mins(5);

/// The same after a first failure. Each one that follows doubles it, up to [`INTERVAL`].
const FIRST_RETRY: Duration = Duration::from_mins(1);

/// For how long numbers are shown. Several agents can use up much of the 5 hours in this
/// time, but a few failures in a row do not take the numbers away.
const TRUE_FOR: Duration = Duration::from_mins(30);

/// From which share on a limit is near, in percent.
const NEAR: u32 = 80;

/// What is known of the usage now, for a client that sent
/// [`Request::WatchUsage`](crate::protocol::Request::WatchUsage).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// Whether Claude Code is being asked. Before the first answer, this is `true` only
    /// once an agent that runs it was found.
    pub asking: bool,
    /// What came of the last time it was asked, or `None` before the first answer.
    pub answer: Option<Answer>,
}

impl Usage {
    /// The last numbers and when Claude Code told them, unless they are too old by `now`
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
    /// Claude Code told it.
    Reported(Report),
    /// It could not be found out.
    Unavailable {
        /// Why, in a sentence for a person.
        reason: String,
        /// What Claude Code told the last time before that, if it did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        earlier: Option<Earlier>,
    },
    /// No agent of any project runs Claude Code, so nothing was asked.
    NotUsed,
}

/// The numbers from before a failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Earlier {
    /// When Claude Code told them.
    #[serde(rename = "at_ms", with = "unix_millis")]
    pub at: SystemTime,
    /// What it told.
    pub report: Report,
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

    /// Calls `ask` while a client watches, again and again. It calls
    /// [`Meter::set_asking`] itself once it knows that there is something to ask, and is
    /// dropped when the last client leaves. Never returns.
    pub(crate) async fn run<A: Future<Output = Finding>>(&self, ask: impl Fn() -> A) {
        loop {
            self.wait_for_watchers(true).await;
            let asking = async {
                let mut failures = 0;
                loop {
                    let finding = ask().await;
                    failures = match finding {
                        Finding::Unavailable { .. } => failures + 1,
                        Finding::Reported(_) | Finding::NotUsed => 0,
                    };
                    self.answer(finding);
                    tokio::select! {
                        () = sleep(pause_after(failures)) => {}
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

    /// Says what came of asking. A failure keeps the numbers from before it.
    fn answer(&self, mut finding: Finding) {
        self.usage.send_modify(|usage| {
            if let Finding::Unavailable { earlier, .. } = &mut finding {
                *earlier = usage.last_told().map(|(at, report)| Earlier {
                    at,
                    report: report.clone(),
                });
            }
            let at = SystemTime::now();
            *usage = Usage {
                asking: false,
                answer: Some(Answer { at, finding }),
            };
        });
    }

    /// Says that Claude Code is being asked, which also wakes the one that asks.
    pub(crate) fn set_asking(&self) {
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
    use std::cell::{Cell, RefCell};
    use std::future::pending;
    use std::sync::Arc;
    use std::time::{Duration, UNIX_EPOCH};

    use serde_json::json;
    use tokio::time::{Instant, advance, sleep};

    use super::{Answer, Earlier, Finding, INTERVAL, Meter, Report, Usage, Watcher};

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
            meter.set_asking();
            sleep(ANSWER).await;
            Finding::NotUsed
        };
        tokio::select! {
            () = meter.run(ask) => {}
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
            () = meter.run(ask) => {}
            () = client => {}
        }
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
    /// from each answer until Claude Code was asked again.
    async fn after(findings: Vec<Finding>) -> (Vec<Answer>, Vec<Duration>) {
        let count = findings.len();
        let left = RefCell::new(findings.into_iter());
        let (answered_at, pauses) = (Cell::new(None), RefCell::new(Vec::new()));
        let meter = Arc::new(Meter::default());
        let ask = || async {
            if let Some(before) = answered_at.get() {
                pauses.borrow_mut().push(Instant::now() - before);
            }
            meter.set_asking();
            sleep(ANSWER).await;
            let next = left.borrow_mut().next();
            let Some(finding) = next else {
                return pending().await;
            };
            answered_at.set(Some(Instant::now()));
            finding
        };
        let client = async {
            let mut watcher = meter.watch();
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
            () = meter.run(ask) => unreachable!(),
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
            asking: false,
            answer: Some(Answer { at, finding }),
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
            asking: false,
            answer: Some(Answer {
                at: UNIX_EPOCH + Duration::from_secs(9),
                finding: Finding::Unavailable {
                    reason: "busy".to_owned(),
                    earlier,
                },
            }),
        };
        let without = json!({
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
