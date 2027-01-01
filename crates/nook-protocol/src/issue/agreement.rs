//! Anyone can write an issue in a public repository and change its text later. So a person agrees
//! to a text and not to an issue, and the label makes a task only while GitHub has exactly that
//! text.

use serde::{Deserialize, Serialize};

use super::Issue;

/// Whether the text of an issue may reach an agent because of its label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Agreement {
    /// A member of the repository wrote the issue.
    NotNeeded,
    /// Nobody has agreed to any text of the issue.
    Missing,
    /// A person has agreed to another text of the issue.
    Outdated,
    Given,
}

impl Agreement {
    #[must_use]
    pub fn is_enough(self) -> bool {
        matches!(self, Self::NotNeeded | Self::Given)
    }
}

/// The answer to [`Request::PlanAgreement`](crate::protocol::Request::PlanAgreement).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgreementPlan {
    /// As GitHub has it now.
    #[serde(flatten)]
    pub issue: Issue,
    /// This is a login.
    pub author: String,
    pub agreement: Agreement,
    /// As a person agreed to it, if that is [`Agreement::Outdated`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agreed_before: Option<Issue>,
}
