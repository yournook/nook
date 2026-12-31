use super::known::IssueRef;

impl IssueRef {
    /// As an issue of `repository` names it.
    #[must_use]
    pub fn new(named: Option<String>, number: u64, repository: &str) -> Self {
        Self {
            repository: named.filter(|named| !named.eq_ignore_ascii_case(repository)),
            number,
        }
    }
}
