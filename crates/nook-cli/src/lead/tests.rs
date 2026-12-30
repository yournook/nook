use clap::Parser;
use nook_core::run::lead::ASKS_BEFORE;

use crate::Cli;

/// Whether `text` is `pattern`, in which `*` stands for any text, as in a rule of Claude Code.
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
        "run --file a.toml --yes",
        "run --yes --file a.toml",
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
    for pattern in ASKS_BEFORE {
        let is_used = |decision: &&str| matches(pattern, &format!("nook {decision}"));
        assert!(decisions.iter().any(is_used), "{pattern}");
    }
}

#[test]
fn a_lead_does_the_rest_without_a_question_of_nook() {
    for command in [
        "nook status",
        "nook run fix",
        "nook run --issue 5",
        "nook run --file a.toml",
        "nook task retry 1",
        "nook lead clear",
    ] {
        assert!(!asks(command), "{command}");
    }
}
