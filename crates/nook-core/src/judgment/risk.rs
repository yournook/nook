//! How much harm the changes of a task do if they are wrong.

use std::cmp::Reverse;

use crate::config::{RiskLevel, RiskRule};
use crate::event::{DiffSummary, MatchedRiskRule, Risk};

/// Judges the risk of `changes` by `rules`. The levels are not added up, so a
/// rule can always be named as the reason.
#[must_use]
pub fn risk(changes: &DiffSummary, rules: &[RiskRule]) -> Risk {
    let matched = |rule: &RiskRule| {
        let files: Vec<String> = changes
            .files
            .iter()
            .filter(|file| rule.paths.iter().any(|pattern| pattern.matches(&file.path)))
            .map(|file| file.path.clone())
            .collect();
        (!files.is_empty()).then(|| MatchedRiskRule {
            level: rule.level,
            reason: rule.reason.clone(),
            files,
        })
    };
    let mut rules: Vec<MatchedRiskRule> = rules.iter().filter_map(matched).collect();
    // The sort is stable, so the order of the settings is kept otherwise.
    rules.sort_by_key(|rule| Reverse(rule.level));
    Risk {
        level: rules.first().map_or(RiskLevel::Low, |rule| rule.level),
        rules,
    }
}

#[cfg(test)]
mod tests {
    use super::risk;
    use crate::config::RiskLevel::{self, High, Low, Medium};
    use crate::config::{ConfigFile, RiskRule};
    use crate::event::{DiffSummary, FileChange, MatchedRiskRule};

    /// The pattern of a rule and its level.
    type Rule = (&'static str, RiskLevel);
    /// The same of a rule that matches, and the files that it matches.
    type Matched = (&'static str, RiskLevel, &'static [&'static str]);

    #[test]
    fn the_risk_is_the_highest_level_of_the_matching_rules_in_any_order() {
        let rule = |(pattern, level): &Rule| RiskRule {
            paths: vec![pattern.parse().unwrap(), "never".parse().unwrap()],
            level: *level,
            reason: format!("because of {pattern}"),
            file: ConfigFile::Project,
        };
        let changes = DiffSummary {
            base_commit: "ba5e".to_owned(),
            files: ["Cargo.lock", "src/a.rs", "src/b.rs"]
                .map(|path| FileChange {
                    path: path.to_owned(),
                    added: Some(1),
                    deleted: Some(0),
                })
                .to_vec(),
        };
        let lock = ("Cargo.lock", High, &["Cargo.lock"][..]);
        let src = ("src/**", Medium, &["src/a.rs", "src/b.rs"][..]);
        let one = ("src/b.rs", Low, &["src/b.rs"][..]);
        let rows: &[(&[Rule], RiskLevel, &[Matched])] = &[
            (&[], Low, &[]),
            (&[("docs/**", High)], Low, &[]),
            (&[("src/b.rs", Low)], Low, &[one]),
            (&[("src/**", Medium)], Medium, &[src]),
            (&[("docs/**", High), ("src/**", Medium)], Medium, &[src]),
            (
                &[("src/b.rs", Low), ("src/**", Medium), ("Cargo.lock", High)],
                High,
                &[lock, src, one],
            ),
            (
                &[("Cargo.lock", High), ("src/**", Medium), ("src/b.rs", Low)],
                High,
                &[lock, src, one],
            ),
            (
                &[("src/**", Medium), ("Cargo.lock", High), ("src/b.rs", Low)],
                High,
                &[lock, src, one],
            ),
        ];
        for (rules, level, expected) in rows {
            let found = risk(&changes, &rules.iter().map(rule).collect::<Vec<_>>());
            let expected: Vec<_> = expected
                .iter()
                .map(|(pattern, level, files)| MatchedRiskRule {
                    level: *level,
                    reason: format!("because of {pattern}"),
                    files: files.iter().map(|&file| file.to_owned()).collect(),
                })
                .collect();
            assert_eq!(found.level, *level, "{rules:?}");
            assert_eq!(found.rules, expected, "{rules:?}");
        }
    }
}
