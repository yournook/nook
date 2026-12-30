use nook_protocol::event::{AgentUnheard, DiffSummary, Signal, SignalKind, Subject};

use super::super::tests::facts;
use super::detect;
use crate::run::judgment::Facts;

#[test]
fn every_run_whose_agent_was_not_heard_is_a_signal_that_says_what_this_means() {
    let agent = |name: &str, advice: Option<&str>| AgentUnheard {
        agent: name.to_owned(),
        advice: advice.map(str::to_owned),
    };
    let unheard = [
        (1, agent("Claude Code", None)),
        (3, agent("The Other Agent", Some("Turn its hooks on"))),
    ];
    let changes = DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: Vec::new(),
    };
    let found = facts(&changes, |facts| {
        detect(&Facts {
            unheard: &unheard,
            ..*facts
        })
    });

    let signal = |run, detail: &str| Signal {
        kind: SignalKind::AgentUnheard,
        subject: Some(Subject::Agent { run }),
        detail: detail.to_owned(),
    };
    assert_eq!(
        found,
        [
            signal(
                1,
                "Claude Code never told Nook in run 1 that it had started, so Nook does not \
                 know what it did and could not have refused anything"
            ),
            signal(
                3,
                "The Other Agent never told Nook in run 3 that it had started, so Nook does \
                 not know what it did and could not have refused anything. Turn its hooks on"
            ),
        ]
    );
}
