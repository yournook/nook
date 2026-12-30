//! The `[retry]` section.

use std::time::Duration;

use strum::VariantArray as _;
use toml::{Table, Value};

use super::Reader;
use nook_protocol::retry::rule::{Failure, RetryRule};

/// The `[retry]` section of one file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RetrySettings {
    max: Option<u32>,
    wait: Option<Duration>,
    on: Option<Vec<Failure>>,
}

impl RetrySettings {
    /// The rule of a project with these settings, whose other keys are those of `home`.
    pub(crate) fn or(self, home: Self) -> RetryRule {
        let default = RetryRule::default();
        RetryRule {
            max: self.max.or(home.max).unwrap_or(default.max),
            wait: self.wait.or(home.wait).unwrap_or(default.wait),
            on: self.on.or(home.on).unwrap_or(default.on),
        }
    }
}

impl Reader {
    pub(super) fn retry(&mut self, root: &Table) -> RetrySettings {
        let table = self.table(Some(root), "", "retry");
        self.unknown_keys(table, "retry", &["max", "wait", "on"]);
        RetrySettings {
            max: self.max_retries(table),
            wait: self.duration(table, "retry", "wait"),
            on: self.failures(table),
        }
    }

    fn max_retries(&mut self, table: Option<&Table>) -> Option<u32> {
        let count = self.get(table, "retry", "max", "an integer", Value::as_integer)?;
        let max = u32::try_from(count).ok();
        if max.is_none() {
            self.issue("retry.max", format!("must be from 0 to {}", u32::MAX));
        }
        max
    }

    fn failures(&mut self, table: Option<&Table>) -> Option<Vec<Failure>> {
        let mut failures = Vec::new();
        for (path, text) in self.strings(table, "retry", "on")? {
            let known = Failure::VARIANTS
                .iter()
                .find(|name| name.to_string() == text);
            match known {
                Some(failure) => failures.push(*failure),
                None => self.issue(
                    path,
                    format!(
                        "unknown value {text:?}, expected \"check\", \"agent\", or \"timeout\""
                    ),
                ),
            }
        }
        Some(failures)
    }
}

#[cfg(test)]
mod tests;
