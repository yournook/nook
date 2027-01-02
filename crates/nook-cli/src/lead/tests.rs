use clap::Parser;
use nook_core::run::lead::ASKS_BEFORE;
use nook_protocol::protocol::Allowed;
use nook_protocol::protocol::samples::features;
use nook_protocol::pull_request::command_to_release;
use nook_protocol::task::TaskId;

use crate::Cli;

/// As in a rule of Claude Code, `*` stands for any text.
fn matches(pattern: &str, text: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == text,
        Some((begin, rest)) => text.strip_prefix(begin).is_some_and(|text| {
            let mut ends = text.char_indices().map(|(at, _)| at).chain([text.len()]);
            ends.any(|at| matches(rest, &text[at..]))
        }),
    }
}

fn asks(command: &str) -> bool {
    let words = command.split(' ');
    Cli::try_parse_from(words).unwrap_or_else(|error| panic!("{command}: {error}"));
    ASKS_BEFORE.iter().any(|pattern| matches(pattern, command))
}

#[test]
fn a_lead_asks_before_each_spelling_of_a_decision_of_the_person() {
    let decisions = [
        "task approve 1",
        "task approve --reason fine 1",
        "task reject 1 --reason no",
        "task merge 1",
        "task merge 1 --pr 2",
        "task close-pr 1",
        "task drop 1",
        "issue agree 1",
    ];
    for decision in decisions {
        for nook in [
            "nook",
            "/opt/a b/nook",
            "nook --host there",
            "./nook --host=there",
        ] {
            // The path is one word for the shell.
            assert!(asks(&format!("{} {decision}", nook.replace("a b", "a"))));
            let command = format!("'{nook}' {decision}");
            let rule = |pattern: &&str| matches(pattern, &command);
            assert!(ASKS_BEFORE.iter().any(rule), "{command}");
        }
    }
}

/// For a lead that asks, the daemon takes it for granted that it has asked. So a request without
/// a rule would be a decision that no person made.
#[test]
fn a_lead_asks_before_every_request_that_needs_a_yes() {
    let requests = { features().into_iter() }.flat_map(|(_, samples)| samples.requests);
    let commands = requests.filter_map(|request| {
        let Allowed::WithYes(command) = request.allowed() else {
            return None;
        };
        Some(command)
    });
    let commands: Vec<String> = commands.collect();
    for command in &commands {
        let rule = |pattern: &&str| matches(pattern, command);
        assert!(ASKS_BEFORE.iter().any(rule), "{command}");
    }
    for pattern in ASKS_BEFORE {
        let is_used = |command: &String| matches(pattern, command);
        assert!(commands.iter().any(is_used), "{pattern}");
    }
    let (holds, releases) = ("nook task hold-merge 7", "nook task hold-merge --release 7");
    let asks = |command: &str| ASKS_BEFORE.iter().any(|it| matches(it, command));
    assert!(asks(releases) && !asks(holds));
    let with_numbers = command_to_release(TaskId::new(7).unwrap(), &[3, 9]);
    assert!(asks(&with_numbers), "{with_numbers}");
}

#[test]
fn a_lead_does_the_rest_without_a_question_of_nook() {
    for command in [
        "nook status",
        "nook run fix",
        "nook run --issue 5",
        "nook task retry 1",
        "nook lead clear",
    ] {
        assert!(!asks(command), "{command}");
    }
}
