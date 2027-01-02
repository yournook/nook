//! What the agents of a task used, and how every client says it.
//!
//! The numbers are what the agents say, so nothing about a task is decided from them.

use nook_words::say;
use serde::{Deserialize, Serialize};

use crate::event::{StateChanged, Unused};
use crate::task::TaskState;
pub use nook_agent::{Amount, Tokens};

pub mod event;

/// The sum over several starts of an agent, such as those of a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokensSoFar {
    told: Tokens,
    /// How many agents started and have told nothing. One of them can still run.
    untold: u32,
    starts: u32,
    /// Those before the task got to Running last.
    earlier_starts: u32,
}

impl Default for TokensSoFar {
    fn default() -> Self {
        Self {
            told: Tokens::NONE,
            untold: 0,
            starts: 0,
            earlier_starts: 0,
        }
    }
}

impl TokensSoFar {
    /// An agent started. Until its tokens are [added](Self::add), it has used an unknown number.
    pub fn start(&mut self) {
        self.untold += 1;
        self.starts += 1;
    }

    /// Follows each change of the state. That an agent started could not be recorded if none has,
    /// and the end of its run says that one ran all the same, or that nobody knows.
    pub fn change_state(&mut self, change: &StateChanged) {
        let has_start = self.starts > self.earlier_starts;
        let can_have_run = (change.says_agent_ran() || change.agent_in_doubt)
            && change.unused != Some(Unused::NotStarted);
        if change.from == TaskState::Running && !has_start && can_have_run {
            self.start();
        }
        if change.to == TaskState::Running {
            self.earlier_starts = self.starts;
        }
    }

    /// Those of the agent that started last.
    pub fn add(&mut self, tokens: Tokens) {
        self.untold = self.untold.saturating_sub(1);
        self.told += tokens;
    }

    /// `None` if no agent has started.
    #[must_use]
    pub fn sum(&self) -> Option<Tokens> {
        let untold = if self.untold > 0 {
            Tokens::UNKNOWN
        } else {
            Tokens::NONE
        };
        (self.starts > 0).then(|| self.told + untold)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.starts == 0
    }
}

const UNITS: [(u64, &str); 3] = [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "k")];

/// With at most three digits in front of the unit, and never more than there are, so that it also
/// fits behind "at least".
#[must_use]
pub fn short(count: u64) -> String {
    let Some((unit, name)) = UNITS.into_iter().find(|&(unit, _)| count >= unit) else {
        return count.to_string();
    };
    let (whole, tenth) = (count / unit, count % unit / (unit / 10));
    if whole >= 100 || tenth == 0 {
        format!("{whole}{name}")
    } else {
        format!("{whole}.{tenth}{name}")
    }
}

#[must_use]
pub fn amount(amount: Amount) -> String {
    told(amount, short)
}

/// Of a [`Tokens::cost_micro_usd`].
#[must_use]
pub fn cost(amount: Amount) -> String {
    told(amount, |micro| match micro / 10_000 {
        0 if micro > 0 => "<$0.01".to_owned(),
        cents => format!("${}.{:02}", cents / 100, cents % 100),
    })
}

fn told(amount: Amount, show: fn(u64) -> String) -> String {
    match amount.count().map(show) {
        None => say!("unknown", as "a number of tokens").to_owned(),
        Some(count) if amount.is_exact() => count,
        Some(count) => say!("at least {count}", count),
    }
}

/// The total, for where there is room for only one number. `None` if nothing is known or used.
#[must_use]
pub fn in_short(tokens: &Tokens) -> Option<String> {
    let total = tokens.total;
    let count = total.count().filter(|&count| count > 0).map(short)?;
    Some(if total.is_exact() {
        say!("{count} tokens", count)
    } else {
        say!("at least {count} tokens", count)
    })
}

/// The same where even that is too long. `+` stands for "at least".
#[must_use]
pub fn tight(tokens: &Tokens) -> Option<String> {
    let total = tokens.total;
    let count = total.count().filter(|&count| count > 0).map(short)?;
    Some(if total.is_exact() {
        count
    } else {
        format!("{count}+")
    })
}

/// Each number with its name. A cost is there only if an agent told one.
#[must_use]
pub fn rows(tokens: &Tokens) -> Vec<(&'static str, String)> {
    let Tokens {
        total,
        input,
        // Then a number about the cache is unknown or not exact, which says it here.
        input_has_cache: _,
        cache_read,
        cache_written,
        output,
        reasoning,
        cost_micro_usd,
    } = *tokens;
    let has_cost = cost_micro_usd.count().is_some();
    let mut rows = vec![
        (say!("total"), amount(total)),
        (say!("input"), amount(input)),
        (say!("read from the cache"), amount(cache_read)),
        (say!("written to the cache"), amount(cache_written)),
        (say!("output"), amount(output)),
        (say!("reasoning in the output"), amount(reasoning)),
    ];
    rows.extend(has_cost.then(|| (say!("cost by the agent"), cost(cost_micro_usd))));
    rows
}

#[cfg(test)]
mod tests;
