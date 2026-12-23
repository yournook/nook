//! How much harm the changes of a task do if they are wrong.

pub(crate) mod event;

use std::cmp::Reverse;

use crate::config::{RiskLevel, RiskRule};
use crate::event::{DiffSummary, MatchedRiskRule, Risk};
use crate::pattern::PathPattern;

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
                    is_new: false,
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
            let found = risk(&changes, &rules.iter().map(rule).collect::<Vec<_>>(), &[]);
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

    #[test]
    fn a_file_outside_every_pattern_of_the_scope_has_a_high_risk() {
        let rule = RiskRule {
            paths: vec!["src/**".parse().unwrap()],
            level: Medium,
            reason: "code".to_owned(),
            file: ConfigFile::Project,
        };
        let medium = MatchedRiskRule {
            level: Medium,
            reason: "code".to_owned(),
            files: vec!["src/a.rs".to_owned()],
        };
        let outside = |scope: &str, files: &[&str]| MatchedRiskRule {
            level: High,
            reason: format!("outside the scope {scope}"),
            files: files.iter().map(|&file| file.to_owned()).collect(),
        };
        let changes = DiffSummary {
            base_commit: "ba5e".to_owned(),
            files: ["Cargo.toml", "docs/a.md", "src/a.rs"]
                .map(|path| FileChange {
                    path: path.to_owned(),
                    is_new: false,
                    added: Some(1),
                    deleted: Some(0),
                })
                .to_vec(),
        };
        let rows: &[(&[&str], Option<MatchedRiskRule>)] = &[
            (&[], None),
            (&["**"], None),
            (&["src", "docs/*", "Cargo.toml"], None),
            (
                &["src/**", "docs/**"],
                Some(outside("src/**, docs/**", &["Cargo.toml"])),
            ),
            (
                &["src/**"],
                Some(outside("src/**", &["Cargo.toml", "docs/a.md"])),
            ),
        ];
        for (scope, expected) in rows {
            let patterns: Vec<_> = scope.iter().map(|text| text.parse().unwrap()).collect();
            let found = risk(&changes, std::slice::from_ref(&rule), &patterns);
            let level = if expected.is_some() { High } else { Medium };
            assert_eq!(found.level, level, "{scope:?}");
            let expected: Vec<_> = expected.iter().chain([&medium]).cloned().collect();
            assert_eq!(found.rules, expected, "{scope:?}");
        }
    }
}
