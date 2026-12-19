//! The task changed a file that makes its risk high.

use std::collections::BTreeMap;

use super::Facts;
use crate::config::RiskLevel;
use crate::event::{Signal, SignalKind, Subject};

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    let mut reasons_by_file: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let rules = facts.risk.rules.iter();
    for rule in rules.filter(|rule| rule.level == RiskLevel::High) {
        for file in &rule.files {
            let reasons = reasons_by_file.entry(file).or_default();
            if !reasons.contains(&&*rule.reason) {
                reasons.push(&rule.reason);
            }
        }
    }
    reasons_by_file
        .into_iter()
        .map(|(path, reasons)| Signal {
            kind: SignalKind::HighRisk,
            subject: Some(Subject::File {
                path: path.to_owned(),
                line: None,
            }),
            detail: format!(
                "the risk is high because {path} changed ({})",
                reasons.join("; ")
            ),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::Facts;
    use super::super::tests::facts;
    use super::detect;
    use crate::config::RiskLevel::{self, High, Medium};
    use crate::event::{DiffSummary, MatchedRiskRule, Risk};

    #[test]
    fn each_file_of_a_high_rule_has_one_signal_with_the_reason_of_every_high_rule() {
        let rule = |level: RiskLevel, reason: &str, files: &[&str]| MatchedRiskRule {
            level,
            reason: reason.to_owned(),
            files: files.iter().map(|&file| file.to_owned()).collect(),
        };
        let risk = Risk {
            level: High,
            rules: vec![
                rule(High, "CI", &["b.yml", "a.yml"]),
                rule(High, "deploys", &["b.yml"]),
                rule(High, "CI", &["b.yml"]),
                rule(Medium, "code", &["a.yml", "c.rs"]),
            ],
        };
        let changes = DiffSummary {
            base_commit: "ba5e".to_owned(),
            files: Vec::new(),
        };
        let found = facts(&changes, |facts| {
            detect(&Facts {
                risk: &risk,
                ..*facts
            })
        });
        let details: Vec<_> = found.iter().map(|signal| signal.detail.as_str()).collect();
        assert_eq!(
            details,
            [
                "the risk is high because a.yml changed (CI)",
                "the risk is high because b.yml changed (CI; deploys)",
            ]
        );
    }
}
