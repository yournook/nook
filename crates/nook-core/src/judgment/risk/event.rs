//! What is recorded about the risk of a task.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::config::RiskLevel;
#[cfg(doc)]
use crate::config::RiskRule;
use crate::event::Event;
use crate::store::EventStore;
#[cfg(doc)]
use crate::store::StoreError;
#[cfg(doc)]
use crate::task::TaskError;
use crate::task::TaskId;

/// The data of [`Event::RiskJudged`]: how much harm the task does if it is wrong.
///
/// No check failed the task, and the risk of its changes was judged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Risk {
    /// The highest level of the `rules`, or low without one.
    pub level: RiskLevel,
    /// Every rule that matches a changed file, the highest level first and
    /// otherwise in the order of the settings. Files outside the scope of the
    /// task are in a high rule of their own, after those of the settings.
    pub rules: Vec<MatchedRiskRule>,
}

/// A [`RiskRule`], or the scope of the task, in [`Risk`] with the changed files
/// that it makes risky.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchedRiskRule {
    /// The level of the rule.
    pub level: RiskLevel,
    /// The reason of the rule.
    pub reason: String,
    /// The paths of the files, relative to the repository root. Never empty.
    pub files: Vec<String>,
}

impl EventStore {
    /// Records the risk of a task.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_risk(&mut self, id: TaskId, risk: Risk) -> Result<(), Error> {
        self.record(id, &Event::RiskJudged(risk))
    }
}

#[cfg(test)]
pub(crate) mod samples {
    use super::{MatchedRiskRule, Risk};
    use crate::config::RiskLevel;
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    pub(crate) fn sample_risk() -> Risk {
        Risk {
            level: RiskLevel::High,
            rules: vec![MatchedRiskRule {
                level: RiskLevel::High,
                reason: "dependency change".to_owned(),
                files: vec!["Cargo.lock".to_owned()],
            }],
        }
    }

    pub(crate) fn all() -> Vec<Response> {
        vec![sample_recorded(19, Event::RiskJudged(sample_risk()))]
    }
}
