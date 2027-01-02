use nook_agent::Tokens;
use serde::{Deserialize, Serialize};

/// The data of [`Event::TokensUsed`](crate::event::Event::TokensUsed): what the agent that started
/// last in this task used, with its subagents. It is recorded at most once for each start of an
/// agent, however that ended, and only if something is known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokensUsed {
    #[serde(flatten)]
    pub tokens: Tokens,
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::TokensUsed;
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use nook_agent::{Amount, Tokens};

    #[must_use]
    pub fn sample_tokens() -> Tokens {
        Tokens {
            total: Amount::exactly(1_250_300),
            input: Amount::exactly(3_100),
            input_has_cache: true,
            cache_read: Amount::exactly(1_200_000),
            cache_written: Amount::exactly(40_000),
            output: Amount::exactly(7_200),
            reasoning: Amount::UNKNOWN,
            cost_micro_usd: Amount::at_least(1_234_567),
        }
    }

    #[must_use]
    pub fn all() -> Vec<Response> {
        let tokens = sample_tokens();
        vec![sample_recorded(
            81,
            Event::TokensUsed(TokensUsed { tokens }),
        )]
    }
}
