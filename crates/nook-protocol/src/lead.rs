use std::fmt;

use serde::{Deserialize, Serialize};

use crate::project::ProjectName;
use crate::project::group::GroupId;

/// Whose lead it is.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeadOf {
    Project(ProjectName),
    Group(GroupId),
}

impl LeadOf {
    /// The key in `projects.toml`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Project(name) => name.as_str(),
            Self::Group(id) => id.as_str(),
        }
    }

    #[must_use]
    pub fn project(&self) -> Option<&ProjectName> {
        match self {
            Self::Project(name) => Some(name),
            Self::Group(_) => None,
        }
    }
}

impl fmt::Display for LeadOf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
