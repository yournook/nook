use std::time::SystemTime;

use nook_client::clock::TimeZone;
use nook_protocol::protocol::Response;
use nook_protocol::protocol::samples::status::all;
use nook_protocol::purpose::Purpose;
use nook_protocol::status::{AgentReport, TaskDetails};
use nook_protocol::task::TaskState;
use nook_protocol::task::samples::task;
use nook_protocol::tokens::{Amount, Tokens, TokensSoFar};

use super::tokens;
use crate::card::{Card, Now};
use crate::details::Look;

fn of(count: u64) -> Tokens {
    Tokens {
        total: Amount::exactly(count),
        ..Tokens::UNKNOWN
    }
}

fn details() -> TaskDetails {
    let mut samples = all().responses.into_iter();
    let details = samples.find_map(|response| match response {
        Response::TaskDetails(details) => Some(*details),
        _ => None,
    });
    details.unwrap()
}

/// #607: what a run was started for stands next to its tokens.
#[test]
fn each_run_says_what_it_was_for_and_used_below_the_sum() {
    let mut details = details();
    let run = |run, purpose, count| AgentReport {
        purpose,
        tokens: Some(of(count)),
        ..AgentReport::new(run, "a".to_owned(), None)
    };
    details.agent_runs = vec![run(1, Purpose::First, 2_000), run(2, Purpose::FixCi, 500)];
    details.agent_runs[1].resumed = true;
    details.task.tokens = Some(Box::new(of(2_500)));
    let section = tokens(&details).unwrap();
    assert_eq!(section.sub.as_deref(), Some("2.5k"));
    let shown = section.items.iter();
    let shown: Vec<_> = shown
        .map(|item| (&*item.name, item.more.as_deref(), item.right.as_deref()))
        .collect();
    let expected = [
        ("All runs", None, Some("2.5k")),
        ("Fix of CI", Some("resumed, run 2"), Some("500")),
        ("First run", Some("new, run 1"), Some("2k")),
    ];
    assert_eq!(shown, expected);
    let Look::Text(text) = &section.items[1].look else {
        panic!("it is a text");
    };
    assert!(text.starts_with("Total  500\nInput  unknown\n"), "{text}");

    details.task.tokens = Some(Box::new(Tokens::UNKNOWN));
    assert_eq!(tokens(&details), None);
}

#[test]
fn a_card_says_how_many_tokens_its_task_used_if_that_is_known() {
    let zone = TimeZone::UTC;
    let now = Now {
        at: SystemTime::now(),
        zone: &zone,
    };
    let mut task = task(TaskState::Running);
    *task.tokens = TokensSoFar::default();
    task.tokens.start();
    assert_eq!(Card::of(&task, now).tokens, None);
    task.tokens.add(of(2_500));
    let said = Card::of(&task, now).tokens;
    assert_eq!(said.as_deref(), Some("2.5k tokens"));
}
