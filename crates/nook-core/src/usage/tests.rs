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

/// Whether a lead waits for the plan does not depend on an account that no new agent uses.
#[test]
fn a_watcher_knows_only_the_accounts_that_new_agents_use_and_says_which_did_not_answer() {
    let id = Some(AccountId::try_from("0000000a".to_owned()).unwrap());
    let (default, work) = (AccountKey::from(kind()), AccountKey { kind: kind(), id });
    let meter = Arc::new(Meter::new([default, work]));
    meter.answer(default, Finding::NotUsed);
    let mut watcher = meter.watch(&no_accounts());
    let account = |key, is_chosen| AccountReport {
        key,
        name: "a name".to_owned(),
        is_chosen,
        running: 0,
        is_left_over: false,
    };
    let list = AccountList {
        accounts: vec![account(default, false), account(work, true)],
        ..AccountList::default()
    };
    watcher.accounts = tokio::sync::watch::channel(list).1;
    let of_kind = |watcher: &Watcher| {
        let mut chosen = watcher.chosen();
        chosen.retain(|usage| usage.key().kind == kind());
        chosen
    };
    assert_eq!(of_kind(&watcher), [Usage::unknown(work)]);
    meter.answer(work, Finding::Reported(report(true)));
    let known = meter.usages.borrow()[1].clone();
    assert!(known.last_told().is_some());
    assert_eq!(of_kind(&watcher), [known]);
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
