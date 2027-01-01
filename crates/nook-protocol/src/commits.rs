use serde::{Deserialize, Serialize};

/// What the first line for a file in a patch begins with.
pub const FILE_HEADER: &[u8] = b"diff --git ";

/// For `a/<name> b/<name>`. Git puts both in quotes if one has a special character. They are the
/// same, because a renamed file is two files here.
#[must_use]
pub fn name_in_header(names: &[u8]) -> &[u8] {
    let first = &names[..names.len() / 2];
    first
        .strip_prefix(b"\"a/")
        .and_then(|name| name.strip_suffix(b"\""))
        .or_else(|| first.strip_prefix(b"a/"))
        .unwrap_or(first)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCommit {
    pub hash: String,
    pub message: String,
}
