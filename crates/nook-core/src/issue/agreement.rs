//! What a person has agreed to about an issue that somebody else wrote.
//!
//! Anyone can write an issue in a public repository and change its text later. So a person
//! agrees to a text and not to an issue: the one that they read is kept, and the label makes
//! a task only while GitHub has exactly that one. Nothing has to notice a change for that.

use serde::{Deserialize, Serialize};

use super::Issue;
use crate::github::is_member;

/// Whether the text of an issue may reach an agent because of its label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Agreement {
    /// It may, because a member of the repository wrote the issue.
    NotNeeded,
    /// It may not, because nobody has agreed to any text of the issue.
    Missing,
    /// It may not, because a person has agreed to another text of the issue.
    Outdated,
    /// It may, because a person has agreed to this text.
    Given,
}

impl Agreement {
    /// That about `current`, whose author is `author_role` to the repository, if `agreed` is
    /// what a person agreed to last.
    pub(crate) fn of(author_role: &str, current: &Issue, agreed: Option<&Issue>) -> Self {
        match agreed {
            _ if is_member(author_role) => Self::NotNeeded,
            None => Self::Missing,
            Some(agreed) if agreed.has_text_of(current) => Self::Given,
            Some(_) => Self::Outdated,
        }
    }

    /// Whether the text may reach an agent.
    #[must_use]
    pub fn is_enough(self) -> bool {
        matches!(self, Self::NotNeeded | Self::Given)
    }
}

/// An issue as a person has to see it before they agree to its text. The answer to
/// [`Request::PlanAgreement`](crate::protocol::Request::PlanAgreement).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgreementPlan {
    /// The issue as GitHub has it now. An agent gets [`Issue::text`] of it.
    #[serde(flatten)]
    pub issue: Issue,
    /// The login of its author.
    pub author: String,
    /// What a person has agreed to so far.
    pub agreement: Agreement,
    /// The issue as a person agreed to it before, if that is [`Agreement::Outdated`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agreed_before: Option<Issue>,
}
