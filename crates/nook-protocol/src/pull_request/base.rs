//! Git finds a branch by its name as it is, and whoever may make one on GitHub chose it. So the
//! name is kept as GitHub has it, but is written out on one line for a person or an agent.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::github::line;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseBranch(String);

impl BaseBranch {
    #[must_use]
    pub fn as_git(&self) -> &str {
        &self.0
    }
}

impl From<String> for BaseBranch {
    fn from(name: String) -> Self {
        Self(name)
    }
}

impl From<&str> for BaseBranch {
    fn from(name: &str) -> Self {
        Self(name.to_owned())
    }
}

impl fmt::Display for BaseBranch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&line(&self.0))
    }
}

#[cfg(test)]
mod tests;
