//! The lines are as the plugin writes them for what `OpenCode` 2.6.7 told it.

use serde_json::json;

use super::{FILE, beginning};
use crate::opencode::OpenCode;
use crate::tokens::tests::{Dir, WIDE, shown, time};
use crate::{Adapter as _, Amount, RunRecords, Tokens};

fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|&arg| arg.to_owned()).collect()
}

const NEW: [&str; 2] = ["run", "--standalone"];
const OLD: [&str; 4] = ["run", "--standalone", "-s", "ses_1"];

/// 2 for what was read from the cache, 3 for what was written to it, 4 of output, and 1 of
/// reasoning, each `times` as often.
fn told(kind: &str, session: &str, message: &str, (input, times): (u64, u64), cost: f64) -> String {
    let data = json!({
        "sessionID": session,
        "assistantMessageID": message,
        "cost": cost,
        "tokens": {
            "input": input,
            "output": 4 * times,
            "reasoning": times,
            "cache": { "read": 2 * times, "write": 3 * times },
        },
    });
    json!({ "type": kind, "data": data }).to_string() + "\n"
}

fn sum(session: &str, used: (u64, u64), cost: f64) -> String {
    told("session.usage.updated", session, "", used, cost)
}

fn ended(session: &str, message: &str, used: (u64, u64), cost: f64) -> String {
    told("session.step.ended", session, message, used, cost)
}

fn plain(kind: &str, session: &str, message: &str) -> String {
    let data = json!({ "sessionID": session, "assistantMessageID": message });
    json!({ "type": kind, "data": data }).to_string() + "\n"
}

fn started(session: &str, message: &str) -> String {
    plain("session.step.started", session, message)
}

fn renamed(session: &str) -> String {
    plain("session.renamed", session, "")
}

fn read(args: &[&str], lines: &[String], is_whole: bool) -> Tokens {
    let dir = Dir::new("opencode-tokens");
    dir.write(FILE, &(beginning(&owned(args)) + &lines.concat()));
    OpenCode
        .tokens(&RunRecords {
            conversations: &[],
            files: dir.path(),
            since: time("2027-01-02T08:10:00Z"),
            is_whole,
            limit: WIDE,
        })
        .unwrap()
}

/// The agent asks for a title and gives two answers, and its subagent gives one.
fn whole_run() -> Vec<String> {
    vec![
        sum("ses_1", (100, 1), 0.25),
        renamed("ses_1"),
        started("ses_1", "msg_1"),
        plain("session.created", "ses_2", ""),
        ended("ses_1", "msg_1", (10, 1), 0.5),
        sum("ses_1", (110, 2), 0.75),
        started("ses_2", "msg_2"),
        ended("ses_2", "msg_2", (5, 1), 0.25),
        sum("ses_2", (5, 1), 0.25),
        started("ses_1", "msg_3"),
        ended("ses_1", "msg_3", (20, 1), 0.5),
        sum("ses_1", (130, 3), 1.25),
    ]
}

/// #607: "Subagents of the agent count".
#[test]
fn a_new_session_counts_as_a_whole_with_its_title_and_its_subagents() {
    let tokens = read(&NEW, &whole_run(), true);
    assert_eq!(shown(&tokens), "175 135 8 12 20 4");
    assert_eq!(tokens.cost_micro_usd, Amount::exactly(1_500_000));
}

/// #607: "Resumed conversations must not be counted twice".
#[test]
fn what_a_session_used_before_the_run_does_not_count() {
    let lines = [
        started("ses_1", "msg_9"),
        ended("ses_1", "msg_9", (10, 1), 0.5),
        sum("ses_1", (5010, 101), 50.5),
        // A compaction is only in the sum.
        sum("ses_1", (5017, 102), 50.75),
    ];
    let tokens = read(&OLD, &lines, true);
    assert_eq!(shown(&tokens), "37+ 17+ 4+ 6+ 10+ 2+");
    assert_eq!(tokens.cost_micro_usd, Amount::at_least(750_000));
}

#[test]
fn a_session_is_new_only_if_nobody_can_have_chosen_an_old_one() {
    for (args, is_new) in [
        (&NEW[..], true),
        // It is a part of the prompt.
        (&["run", "--", "-c"], true),
        (&OLD, false),
        (&["run", "-sses_1"], false),
        (&["run", "--session=ses_1"], false),
        (&["run", "--continue"], false),
        // A conversation with a person.
        (&["--standalone"], false),
        (&["--standalone", "--", "run"], false),
    ] {
        let line = format!("{{\"type\":\"nook.started\",\"is_new\":{is_new}}}\n");
        assert_eq!(beginning(&owned(args)), line, "{args:?}");
    }
}

#[test]
fn what_is_missing_makes_the_numbers_a_lower_bound() {
    let shows = |lines: &[String], is_whole| shown(&read(&NEW, lines, is_whole));
    let all = whole_run();
    let expected = "175+ 135+ 8+ 12+ 20+ 4+";
    assert_eq!(shows(&all, false), expected);
    for missing in [
        started("ses_1", "msg_4"),
        plain("session.step.failed", "ses_1", "msg_4"),
        json!({ "type": "nook.lost" }).to_string() + "\n",
        "{\"type\":\"session.step.sta\n".to_owned(),
    ] {
        let lines = [all.as_slice(), std::slice::from_ref(&missing)].concat();
        assert_eq!(shows(&lines, true), expected, "{missing}");
    }
    // The last sum did not come anymore.
    assert_eq!(shows(&all[1..5], true), "20+ 10+ 2+ 3+ 5+ 1+");
    assert_eq!(shows(&all[..11], true), "145+ 115+ 6+ 9+ 15+ 3+");
}

/// `OpenCode` writes 0 for what the provider does not tell.
#[test]
fn a_zero_is_unknown() {
    let used =
        json!({ "input": 7, "output": 3, "reasoning": 0, "cache": { "read": 0, "write": 0 } });
    let line = |kind| {
        let data = json!({
            "sessionID": "ses_1", "assistantMessageID": "m", "cost": 0, "tokens": used.clone(),
        });
        json!({ "type": kind, "data": data }).to_string() + "\n"
    };
    let lines = [line("session.step.ended"), line("session.usage.updated")];
    let tokens = read(&NEW, &lines, true);
    assert_eq!(shown(&tokens), "10+ 7+c - - 3+ -");
    assert_eq!(tokens.cost_micro_usd, Amount::UNKNOWN);
    assert_eq!(read(&NEW, &[], true), Tokens::UNKNOWN);

    // A model without a price answered too.
    let lines = [
        lines[0].clone(),
        ended("ses_1", "msg_2", (1, 1), 0.5),
        sum("ses_1", (8, 1), 0.5),
    ];
    let tokens = read(&NEW, &lines, true);
    assert_eq!(tokens.cost_micro_usd, Amount::at_least(500_000));
}

/// `OpenCode` asks for it beside the first answer, and ends without waiting for it.
#[test]
fn a_session_of_the_agent_whose_title_is_in_no_sum_has_used_at_least_that() {
    let of_title = (100, 1);
    let run = |title: Option<(u64, u64)>, is_renamed: bool, sums: (u64, u64)| {
        let lines = [
            title.map(|used| sum("ses_1", used, 0.25)),
            is_renamed.then(|| renamed("ses_1")),
            Some(started("ses_1", "msg_1")),
            Some(ended("ses_1", "msg_1", (10, 1), 0.5)),
            Some(sum("ses_1", sums, 0.75)),
        ];
        let lines: Vec<_> = lines.into_iter().flatten().collect();
        shown(&read(&NEW, &lines, true))
    };
    assert_eq!(run(Some(of_title), true, (110, 2)), "130 110 4 6 10 2");
    // Its request still ran, or the provider did not tell what it used.
    assert_eq!(run(None, false, (10, 1)), "20+ 10+ 2+ 3+ 5+ 1+");
    assert_eq!(run(None, true, (10, 1)), "20+ 10+ 2+ 3+ 5+ 1+");
    // Something else is in the sum, such as the beginning of the title.
    let no_title = run(Some(of_title), false, (110, 2));
    assert_eq!(no_title, "130+ 110+ 4+ 6+ 10+ 2+");
    // A sum that lacks the step.
    assert_eq!(run(None, true, (100, 0)), "110+ 100+ 2+ 3+ 5+ 1+");
}

/// The first attempt told nothing.
#[test]
fn a_step_that_was_tried_again_makes_the_numbers_a_lower_bound() {
    let mut lines = whole_run();
    lines.insert(2, started("ses_1", "msg_1"));
    let tokens = read(&NEW, &lines, true);
    assert_eq!(shown(&tokens), "175+ 135+ 8+ 12+ 20+ 4+");
}

#[test]
fn an_old_session_whose_first_sum_lacks_the_step_does_not_count_as_a_whole() {
    let lines = [
        ended("ses_1", "msg_9", (10, 1), 0.5),
        sum("ses_1", (5000, 0), 50.0),
    ];
    let tokens = read(&OLD, &lines, true);
    assert_eq!(shown(&tokens), "20+ 10+ 2+ 3+ 5+ 1+");
}

#[test]
fn a_step_without_a_price_makes_only_the_cost_a_lower_bound() {
    let mut lines = whole_run();
    // Another one with a price follows.
    lines[4] = ended("ses_1", "msg_1", (10, 1), 0.0);
    let tokens = read(&NEW, &lines, true);
    assert_eq!(shown(&tokens), "175 135 8 12 20 4");
    assert_eq!(tokens.cost_micro_usd, Amount::at_least(1_500_000));
}
