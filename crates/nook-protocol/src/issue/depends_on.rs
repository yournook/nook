//! An issue that another one needs, as its text names it.

use super::known::IssueRef;

impl IssueRef {
    /// The issue `number` of the repository `named`, as an issue of `repository` names it.
    #[must_use]
    pub fn new(named: Option<String>, number: u64, repository: &str) -> Self {
        Self {
            repository: named.filter(|named| !named.eq_ignore_ascii_case(repository)),
            number,
        }
    }
}
