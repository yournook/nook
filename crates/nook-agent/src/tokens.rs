//! How many tokens an agent used, as far as it says so. What it does not say is unknown and never
//! 0, also in a sum.

use std::iter::Sum;
use std::ops::{Add, AddAssign};
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

/// A number of which at least a part can be unknown. Serialized, it is `null` if all of it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Option<Counted>", into = "Option<Counted>")]
pub struct Amount {
    count: u64,
    /// "At least 0" says nothing, so 0 without this is unknown.
    is_exact: bool,
}

#[derive(Serialize, Deserialize)]
struct Counted {
    count: u64,
    is_exact: bool,
}

impl From<Option<Counted>> for Amount {
    fn from(counted: Option<Counted>) -> Self {
        counted.map_or(Self::UNKNOWN, |Counted { count, is_exact }| Self {
            count,
            is_exact,
        })
    }
}

impl From<Amount> for Option<Counted> {
    fn from(amount: Amount) -> Self {
        let is_exact = amount.is_exact;
        amount.count().map(|count| Counted { count, is_exact })
    }
}

impl Amount {
    pub const UNKNOWN: Self = Self {
        count: 0,
        is_exact: false,
    };

    #[must_use]
    pub const fn exactly(count: u64) -> Self {
        Self {
            count,
            is_exact: true,
        }
    }

    #[must_use]
    pub const fn at_least(count: u64) -> Self {
        Self {
            count,
            is_exact: false,
        }
    }

    /// For an agent that says 0 also if it was not told the number.
    #[must_use]
    pub const fn unless_zero(self) -> Self {
        if self.count == 0 { Self::UNKNOWN } else { self }
    }

    /// `None` if it is unknown. Without [`Amount::is_exact`], it is at least that.
    #[must_use]
    pub fn count(self) -> Option<u64> {
        (self.count > 0 || self.is_exact).then_some(self.count)
    }

    #[must_use]
    pub fn is_exact(self) -> bool {
        self.is_exact
    }

    fn of(count: u64, is_exact: bool) -> Self {
        Self { count, is_exact }
    }
}

impl Add for Amount {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self {
            count: self.count.saturating_add(other.count),
            is_exact: self.is_exact && other.is_exact,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tokens {
    /// The whole input and output. It can be known although one of its parts is not.
    pub total: Amount,
    /// Neither read from the cache nor written to it, but see [`Self::input_has_cache`].
    pub input: Amount,
    /// Whether an agent did not say how much it read from the cache or wrote to it. That is in
    /// [`Self::input`] then, if there was any. The [total](Self::total) and the
    /// [output](Self::output) are as good as ever.
    pub input_has_cache: bool,
    pub cache_read: Amount,
    pub cache_written: Amount,
    /// With the reasoning.
    pub output: Amount,
    pub reasoning: Amount,
    /// In millionths of a US dollar. Nook knows no prices, so this is there only if the agent says
    /// it. With a plan, it is not what the user pays.
    pub cost_micro_usd: Amount,
}

impl Tokens {
    pub const UNKNOWN: Self = Self::all(Amount::UNKNOWN);
    /// The sum of nothing.
    pub const NONE: Self = Self::all(Amount::exactly(0));

    const fn all(amount: Amount) -> Self {
        Self {
            total: amount,
            input: amount,
            input_has_cache: false,
            cache_read: amount,
            cache_written: amount,
            output: amount,
            reasoning: amount,
            cost_micro_usd: amount,
        }
    }

    /// For an agent that says 0 also if it was not told a number about the cache.
    pub(crate) fn without_untold_cache(self) -> Self {
        let (read, written) = (
            self.cache_read.unless_zero(),
            self.cache_written.unless_zero(),
        );
        let is_untold = [read, written]
            .iter()
            .any(|cached| cached.count().is_none());
        Self {
            input_has_cache: self.input.count().is_some() && is_untold,
            cache_read: read,
            cache_written: written,
            ..self
        }
    }

    #[must_use]
    pub fn is_unknown(&self) -> bool {
        *self == Self::UNKNOWN
    }
}

impl Add for Tokens {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self {
            total: self.total + other.total,
            input: self.input + other.input,
            input_has_cache: self.input_has_cache || other.input_has_cache,
            cache_read: self.cache_read + other.cache_read,
            cache_written: self.cache_written + other.cache_written,
            output: self.output + other.output,
            reasoning: self.reasoning + other.reasoning,
            cost_micro_usd: self.cost_micro_usd + other.cost_micro_usd,
        }
    }
}

impl AddAssign for Tokens {
    fn add_assign(&mut self, other: Self) {
        *self = *self + other;
    }
}

impl Sum for Tokens {
    fn sum<I: Iterator<Item = Self>>(all: I) -> Self {
        all.fold(Self::NONE, Add::add)
    }
}

/// What an agent left of one run, for [`Adapter::tokens`](crate::Adapter::tokens).
#[derive(Debug, Clone, Copy)]
pub struct RunRecords<'a> {
    /// Those of this run. They can have earlier runs in them.
    pub conversations: &'a [SpokenIn<'a>],
    /// [`StartContext::files`](crate::StartContext::files) of the run.
    pub files: &'a Path,
    /// Nothing that the agent did in this run is older.
    pub since: SystemTime,
    /// Whether the agent ended by itself. Otherwise an answer can be missing, so no number is exact.
    pub is_whole: bool,
    pub limit: ReadLimit,
}

/// For everything that is read of one run together. What was not read makes the numbers a lower
/// bound.
#[derive(Debug, Clone, Copy)]
pub struct ReadLimit {
    pub bytes: u64,
    pub time: Duration,
}

#[derive(Debug, Clone, Copy)]
pub struct SpokenIn<'a> {
    pub session: &'a str,
    /// The agent named it, so it can be anything. `None` if it named none.
    pub transcript: Option<&'a Path>,
}

/// The sum of several answers. Its parts do not overlap, but for the reasoning.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Used {
    pub(crate) input: u64,
    pub(crate) cache_read: u64,
    pub(crate) cache_written: u64,
    pub(crate) output: u64,
    pub(crate) reasoning: u64,
    /// In US dollars.
    pub(crate) cost: f64,
}

impl Used {
    /// `None` if `earlier` is no part of this.
    pub(crate) fn since(self, earlier: Self) -> Option<Self> {
        Some(Self {
            input: self.input.checked_sub(earlier.input)?,
            cache_read: self.cache_read.checked_sub(earlier.cache_read)?,
            cache_written: self.cache_written.checked_sub(earlier.cache_written)?,
            output: self.output.checked_sub(earlier.output)?,
            reasoning: self.reasoning.checked_sub(earlier.reasoning)?,
            cost: (self.cost - earlier.cost).max(0.0),
        })
    }

    pub(crate) fn has_tokens(self) -> bool {
        Self { cost: 0.0, ..self } != Self::default()
    }

    /// For two counts of the same, each of which can have missed something.
    pub(crate) fn or_more(self, other: Self) -> Self {
        Self {
            input: self.input.max(other.input),
            cache_read: self.cache_read.max(other.cache_read),
            cache_written: self.cache_written.max(other.cache_written),
            output: self.output.max(other.output),
            reasoning: self.reasoning.max(other.reasoning),
            cost: self.cost.max(other.cost),
        }
    }

    /// Without a cost, and with a reasoning of 0 as unknown: no agent says 0 only if it knows that.
    pub(crate) fn tokens(self, is_exact: bool) -> Tokens {
        let amount = |count| Amount::of(count, is_exact);
        let parts = [self.input, self.cache_read, self.cache_written, self.output];
        Tokens {
            total: amount(parts.into_iter().fold(0, u64::saturating_add)),
            input: amount(self.input),
            input_has_cache: false,
            cache_read: amount(self.cache_read),
            cache_written: amount(self.cache_written),
            output: amount(self.output),
            reasoning: amount(self.reasoning).unless_zero(),
            cost_micro_usd: Amount::UNKNOWN,
        }
    }

    pub(crate) fn cost(self, is_exact: bool) -> Amount {
        // A number that is too large or none at all becomes one that fits.
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the cast saturates, and nothing costs less than 0"
        )]
        let micro = (self.cost * 1e6).round() as u64;
        Amount::of(micro, is_exact)
    }
}

impl AddAssign for Used {
    fn add_assign(&mut self, other: Self) {
        self.input = self.input.saturating_add(other.input);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_written = self.cache_written.saturating_add(other.cache_written);
        self.output = self.output.saturating_add(other.output);
        self.reasoning = self.reasoning.saturating_add(other.reasoning);
        self.cost += other.cost;
    }
}

impl Sum for Used {
    fn sum<I: Iterator<Item = Self>>(all: I) -> Self {
        all.fold(Self::default(), |mut sum, used| {
            sum += used;
            sum
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
