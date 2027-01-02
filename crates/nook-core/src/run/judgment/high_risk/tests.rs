use nook_protocol::event::{DiffSummary, MatchedRiskRule, Risk};

use super::super::Facts;
use super::super::tests::facts;
use super::detect;
use crate::records::config::RiskLevel::{self, High, Medium};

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
        skips_ci: Some(false),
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
    // The screens show only the rest beside the path.
    assert_eq!(found[1].special().as_deref(), Some("CI; deploys"));
}
