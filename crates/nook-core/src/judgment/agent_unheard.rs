//! An agent whose kind tells Nook when it starts ended without doing so, and nobody has decided
//! about the task since.
//!
//! Its hook did not run, for example because a setting turns hooks off or a new version of the
//! agent ignores them. So nothing that it did was seen, and nothing could have been refused.

use super::Facts;
use crate::event::{Signal, SignalKind};

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    facts
        .unheard
        .iter()
        .map(|(run, unheard)| Signal {
            kind: SignalKind::AgentUnheard,
            subject: None,
            detail: format!(
                "{} never told Nook in run {run} that it had started, so Nook does not know what \
                 it did and could not have refused anything{}",
                unheard.agent,
                { unheard.advice.as_ref() }
                    .map_or_else(String::new, |advice| format!(". {advice}"))
            ),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::tests::facts;
    use super::detect;
    use crate::event::{AgentUnheard, DiffSummary, Signal, SignalKind};
    use crate::judgment::Facts;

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

        let signal = |detail: &str| Signal {
            kind: SignalKind::AgentUnheard,
            subject: None,
            detail: detail.to_owned(),
        };
        assert_eq!(
            found,
            [
                signal(
                    "Claude Code never told Nook in run 1 that it had started, so Nook does not \
                     know what it did and could not have refused anything"
                ),
                signal(
                    "The Other Agent never told Nook in run 3 that it had started, so Nook does \
                     not know what it did and could not have refused anything. Turn its hooks on"
                ),
            ]
        );
    }
}
