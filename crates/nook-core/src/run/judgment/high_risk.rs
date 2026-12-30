//! The task changed a file that makes its risk high.

use std::collections::BTreeMap;

use nook_protocol::event::{Signal, SignalKind, Subject};

use super::Facts;
use crate::records::config::RiskLevel;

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
mod tests;
