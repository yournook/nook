//! How much harm the changes of a task do if they are wrong.

use std::cmp::Reverse;

use nook_protocol::event::{DiffSummary, MatchedRiskRule, Risk};
use nook_protocol::pattern::PathPattern;

use crate::records::config::{RiskLevel, RiskRule};

pub(crate) mod event;

/// Judges the risk of `changes` by `rules`, and by `scope` if it is not empty: a
/// file that none of its patterns matches has a high risk. The levels are not
/// added up, so a rule can always be named as the reason.
#[must_use]
pub fn risk(changes: &DiffSummary, rules: &[RiskRule], scope: &[PathPattern]) -> Risk {
    let mut rules: Vec<MatchedRiskRule> = rules
        .iter()
        .filter_map(|rule| {
            matched(changes, rule.level, &rule.reason, |path| {
                any_matches(&rule.paths, path)
            })
        })
        .collect();
    if !scope.is_empty() {
        let patterns: Vec<String> = scope.iter().map(PathPattern::to_string).collect();
        let reason = format!("outside the scope {}", patterns.join(", "));
        rules.extend(matched(changes, RiskLevel::High, &reason, |path| {
            !any_matches(scope, path)
        }));
    }
    // The sort is stable, so the order of the settings is kept otherwise.
    rules.sort_by_key(|rule| Reverse(rule.level));
    Risk {
        level: rules.first().map_or(RiskLevel::Low, |rule| rule.level),
        rules,
    }
}

/// The rule with `level` and `reason` and the files in `changes` whose path
/// `is_risky` is true for, or `None` if there is no such file.
fn matched(
    changes: &DiffSummary,
    level: RiskLevel,
    reason: &str,
    is_risky: impl Fn(&str) -> bool,
) -> Option<MatchedRiskRule> {
    let files: Vec<String> = changes
        .files
        .iter()
        .filter(|file| is_risky(&file.path))
        .map(|file| file.path.clone())
        .collect();
    (!files.is_empty()).then(|| MatchedRiskRule {
        level,
        reason: reason.to_owned(),
        files,
    })
}

fn any_matches(patterns: &[PathPattern], path: &str) -> bool {
    patterns.iter().any(|pattern| pattern.matches(path))
}

#[cfg(test)]
mod tests;
