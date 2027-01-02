//! They protect `docs/terminal-ui/tokens.md`. How it looks is in the golden files of
//! `fixtures/tokens.rs`.

use nook_protocol::tokens::Tokens;

use super::{Show, tokens};
use crate::fixtures::*;

#[test]
fn every_run_has_what_it_was_for_and_its_total_below_the_sum() {
    let (_, results) = with_tokens();
    let section = tokens(&results.details).unwrap();
    assert_eq!(section.title, "Tokens  at least 2.1M");
    let lines = section.items.iter();
    let lines: Vec<_> = lines
        .map(|item| [&*item.text, &*item.beside, &*item.right])
        .collect();
    let expected = [
        ["All runs", "", "at least 2.1M"],
        ["Fix of a review", "resumed, run 3", "at least 850k"],
        ["Automatic retry", "new, run 2", "unknown"],
        ["First run", "new, run 1", "1.3M"],
    ];
    assert_eq!(lines, expected);
    let Show::Text(text) = &section.items[3].show else {
        panic!("it is a text");
    };
    let text: Vec<_> = text.lines().take(7).collect();
    let expected = [
        "Total                    1.3M",
        "Input                    12k",
        "Read from the cache      1.2M",
        "Written to the cache     60k",
        "Output                   28k",
        "Reasoning in the output  unknown",
        "Cost by the agent        $1.84",
    ];
    assert_eq!(text, expected);
}

#[test]
fn one_run_needs_no_sum_and_nothing_known_needs_no_section() {
    let (_, mut results) = with_tokens();
    let details = &mut results.details;
    details.agent_runs.truncate(1);
    assert_eq!(tokens(details).unwrap().items.len(), 1);
    details.task.tokens = Some(Box::new(Tokens::UNKNOWN));
    assert!(tokens(details).is_none());
    details.task.tokens = None;
    assert!(tokens(details).is_none());
}
