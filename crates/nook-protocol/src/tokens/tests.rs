use super::{Amount, Tokens, TokensSoFar, amount, cost, in_short, rows, short, tight};
use crate::config::Failure;
use crate::event::samples::change;
use crate::event::{StateChanged, Unused};
use crate::task::samples::task;
use crate::task::{Task, TaskState};
use crate::tokens::event::samples::sample_tokens;

#[test]
fn a_count_is_never_shown_as_more_than_it_is() {
    for (count, shown) in [
        (0, "0"),
        (999, "999"),
        (1_000, "1k"),
        (1_099, "1k"),
        (1_999, "1.9k"),
        (99_999, "99.9k"),
        (123_999, "123k"),
        (999_999, "999k"),
        (1_250_300, "1.2M"),
        (3_000_000_000, "3B"),
    ] {
        assert_eq!(short(count), shown);
    }
}

/// #607: "a number that an agent does not give is unknown and never 0".
#[test]
fn what_is_not_known_is_said() {
    assert_eq!(amount(Amount::exactly(0)), "0");
    assert_eq!(amount(Amount::UNKNOWN), "unknown");
    assert_eq!(amount(Amount::at_least(1_500)), "at least 1.5k");
    assert_eq!(cost(Amount::exactly(1_239_999)), "$1.23");
    assert_eq!(cost(Amount::exactly(0)), "$0.00");
    assert_eq!(cost(Amount::at_least(9_999)), "at least <$0.01");
    let total = |total| {
        in_short(&Tokens {
            total,
            ..Tokens::UNKNOWN
        })
    };
    assert_eq!(total(Amount::exactly(5)).unwrap(), "5 tokens");
    assert_eq!(total(Amount::at_least(5)).unwrap(), "at least 5 tokens");
    assert_eq!(total(Amount::exactly(0)), None);
    assert_eq!(total(Amount::UNKNOWN), None);
    let tight = |total| {
        tight(&Tokens {
            total,
            ..Tokens::UNKNOWN
        })
    };
    assert_eq!(tight(Amount::exactly(5)).unwrap(), "5");
    assert_eq!(tight(Amount::at_least(5)).unwrap(), "5+");
    assert_eq!(tight(Amount::exactly(0)), None);
}

/// #607: a cost is shown "only if the agent told it".
#[test]
fn there_is_a_cost_only_if_it_was_told() {
    let has_cost = |tokens: &Tokens| rows(tokens).iter().any(|(name, _)| name.contains("cost"));
    assert!(has_cost(&sample_tokens()));
    assert!(!has_cost(&Tokens {
        cost_micro_usd: Amount::UNKNOWN,
        ..sample_tokens()
    }));
}

/// #607: "also in a sum (\"at least ...\")".
#[test]
fn an_agent_that_told_nothing_makes_the_sum_a_lower_bound() {
    let mut so_far = TokensSoFar::default();
    assert_eq!(so_far.sum(), None);
    so_far.start();
    assert_eq!(so_far.sum(), Some(Tokens::UNKNOWN));
    so_far.add(sample_tokens());
    assert_eq!(so_far.sum(), Some(sample_tokens()));
    so_far.start();
    let sum = so_far.sum().unwrap();
    assert_eq!(sum.total, Amount::at_least(1_250_300));
    so_far.add(sample_tokens());
    assert_eq!(so_far.sum().unwrap().total, Amount::exactly(2_500_600));
}

/// Otherwise the sum begins again at 0 for a client, or for the next daemon.
/// Otherwise the sum passes for all that the agents used. An agent goes on if it cannot be recorded
/// that it started.
#[test]
fn an_agent_whose_start_is_not_recorded_counts_if_the_end_of_its_run_says_that_it_ran() {
    let begins = change(TaskState::Preparing, TaskState::Running, "");
    let succeeds = change(TaskState::Running, TaskState::Verifying, "");
    let breaks_off = change(TaskState::Running, TaskState::Error, "");
    let fails = StateChanged {
        failure: Some(Failure::Agent),
        ..breaks_off.clone()
    };
    let nobody_knows = StateChanged {
        agent_in_doubt: true,
        ..breaks_off.clone()
    };
    let checked_at_once = StateChanged {
        unused: Some(Unused::NotStarted),
        ..succeeds.clone()
    };
    for (end, is_started, sum) in [
        (&succeeds, true, Amount::exactly(5)),
        (&succeeds, false, Amount::at_least(5)),
        (&fails, false, Amount::at_least(5)),
        (&nobody_knows, false, Amount::at_least(5)),
        // Its command is missing, or the gates could run without it.
        (&breaks_off, false, Amount::exactly(5)),
        (&checked_at_once, false, Amount::exactly(5)),
    ] {
        let mut so_far = TokensSoFar::default();
        let five = Tokens {
            total: Amount::exactly(5),
            ..Tokens::NONE
        };
        so_far.change_state(&begins);
        so_far.start();
        so_far.add(five);
        so_far.change_state(&succeeds);
        so_far.change_state(&begins);
        if is_started {
            so_far.start();
            so_far.add(Tokens::NONE);
        }
        so_far.change_state(end);
        assert_eq!(so_far.sum().unwrap().total, sum, "{end:?}");
    }
}

#[test]
fn a_task_keeps_its_sum_where_it_is_stored() {
    let read_back = |task: &Task| {
        let json = serde_json::to_value(task).unwrap();
        let has_sum = json.get("tokens").is_some();
        (serde_json::from_value::<Task>(json).unwrap(), has_sum)
    };
    let mut task = task(TaskState::Running);
    assert_eq!(read_back(&task), (task.clone(), false));
    task.tokens.start();
    assert_eq!(read_back(&task), (task.clone(), true));
}
