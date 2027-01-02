use nook_core::records::status::{AgentReport, TaskReport};
use nook_core::records::task::TaskState;
use nook_protocol::next_start::StartReport;
use nook_protocol::purpose::Purpose;
use nook_protocol::tokens::{Amount, Tokens};

use super::{column, sections};
use crate::status::tests::ended;

fn report() -> TaskReport {
    ended(TaskState::Passed, "", StartReport::default())
}

fn run(number: u32, purpose: Purpose, tokens: Option<Tokens>) -> AgentReport {
    AgentReport {
        purpose,
        tokens,
        ..AgentReport::new(number, "a".to_owned(), None)
    }
}

/// #607: "`nook status <task>` [...] show tokens of each run and of the task".
#[test]
fn each_run_says_what_it_was_for_and_used_and_the_last_row_has_the_sum() {
    let mut task = report();
    let unknown = Tokens::UNKNOWN;
    let known = Tokens {
        total: Amount::exactly(1_250_300),
        input: Amount::exactly(3_100),
        input_has_cache: false,
        cache_read: Amount::exactly(1_200_000),
        cache_written: Amount::exactly(40_000),
        output: Amount::exactly(7_200),
        reasoning: Amount::UNKNOWN,
        cost_micro_usd: Amount::at_least(1_234_567),
    };
    task.tokens = Some(Box::new(known + unknown));
    let runs = [
        run(1, Purpose::First, Some(known)),
        AgentReport {
            resumed: true,
            ..run(2, Purpose::FixReview, Some(unknown))
        },
        // Its agent has not started.
        run(3, Purpose::Retry, None),
    ];
    let expected = "
tokens
  RUN  FOR              CONVERSATION  TOTAL          INPUT          CACHE READ     CACHE WRITTEN  OUTPUT         REASONING  COST
  1    first run        new           1.2M           3.1k           1.2M           40k            7.2k           unknown    at least $1.23
  2    fix of a review  resumed       unknown        unknown        unknown        unknown        unknown        unknown    -
  all                                 at least 1.2M  at least 3.1k  at least 1.2M  at least 40k   at least 7.2k  unknown    at least $1.23
";
    assert_eq!(sections(&task, &runs), expected);
    let text = sections(&task, &runs[..1]);
    assert!(!text.contains("all"), "{text}");
}

#[test]
fn without_a_number_there_is_no_section_and_no_column() {
    let mut task = report();
    assert_eq!(sections(&task, &[run(1, Purpose::First, None)]), "");
    assert_eq!(column(&[&task]), None);
    task.tokens = Some(Box::new(Tokens::UNKNOWN));
    let runs = [run(1, Purpose::First, Some(Tokens::UNKNOWN))];
    assert_eq!(sections(&task, &runs), "");
    assert_eq!(column(&[&task]), None);

    let mut other = report();
    other.tokens = Some(Box::new(Tokens {
        total: Amount::at_least(2_000),
        ..Tokens::UNKNOWN
    }));
    let cells = column(&[&task, &other, &report()]).unwrap();
    assert_eq!(cells, ["unknown", "at least 2k", ""]);
}
