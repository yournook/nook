use nook_protocol::purpose::Purpose;
use nook_protocol::status::AgentReport;
use nook_protocol::tokens::{Amount, Tokens, TokensSoFar};

use super::*;
use crate::app::App;
use crate::reader::Results;
use crate::theme::Scheme;

fn first() -> Tokens {
    Tokens {
        total: Amount::exactly(1_300_000),
        input: Amount::exactly(12_000),
        input_has_cache: false,
        cache_read: Amount::exactly(1_200_000),
        cache_written: Amount::exactly(60_000),
        output: Amount::exactly(28_000),
        reasoning: Amount::UNKNOWN,
        cost_micro_usd: Amount::exactly(1_840_000),
    }
}

fn stopped() -> Tokens {
    Tokens {
        total: Amount::at_least(850_000),
        ..Tokens::UNKNOWN
    }
}

/// Of agents that each told this, or nothing.
pub(crate) fn used(each: &[Option<Tokens>]) -> TokensSoFar {
    let mut all = TokensSoFar::default();
    for told in each {
        all.start();
        if let Some(told) = told {
            all.add(*told);
        }
    }
    all
}

/// The second of the three agents told nothing, and the last one was stopped.
pub(crate) fn with_tokens() -> (Task, Results) {
    let overview = Task {
        runs: 3,
        tokens: Box::new(used(&[Some(first()), None, Some(stopped())])),
        ..task(24, TaskState::Passed, "every check passed", 300)
    };
    let run = |run, purpose, tokens| AgentReport {
        purpose,
        tokens: Some(tokens),
        ..agent_run(run, "claude", "Add the limit", "Add the limit")
    };
    let runs = vec![
        run(1, Purpose::First, first()),
        run(2, Purpose::AutoRetry, Tokens::UNKNOWN),
        AgentReport {
            resumed: true,
            ..run(3, Purpose::FixReview, stopped())
        },
    ];
    let results = asked_in(results(&overview), runs);
    (overview, results)
}

pub(crate) fn tokens_chosen(scheme: Scheme, size: (u16, u16)) -> App {
    let (overview, results) = with_tokens();
    let mut app = app(scheme, vec![overview]);
    screen(&mut app, size);
    open(&mut app, results, &named);
    open_more(&mut app);
    go_down_to(&mut app, "Tokens: First run");
    app
}

/// In the top line of each card, as long as there is room.
#[test]
fn the_details_and_the_cards_say_how_many_tokens_a_task_used() {
    use crate::golden::{golden_of, golden_screens};

    golden_screens(|scheme, size| vec![("tokens", tokens_chosen(scheme, size))]);
    golden_of("board-tokens", &[(80, 24), (120, 34), (200, 40)], |size| {
        let other = Task {
            tokens: Box::new(used(&[Some(first())])),
            ..task(25, TaskState::Passed, "every check passed", 4000)
        };
        let unknown = Task {
            tokens: Box::new(used(&[None])),
            ..task(26, TaskState::Passed, "every check passed", 9000)
        };
        let mut app = app(Scheme::Dark, vec![with_tokens().0, other, unknown]);
        render(&mut app, size.0, size.1);
        app
    });
}
