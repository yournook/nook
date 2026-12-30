//! Finding what a person has agreed to about an issue that somebody else wrote.

use super::Issue;
use crate::repository::github::is_member;

pub use nook_protocol::issue::agreement::*;

/// That about `current`, whose author is `author_role` to the repository, if `agreed` is
/// what a person agreed to last.
pub(crate) fn of(author_role: &str, current: &Issue, agreed: Option<&Issue>) -> Agreement {
    match agreed {
        _ if is_member(author_role) => Agreement::NotNeeded,
        None => Agreement::Missing,
        Some(agreed) if agreed.has_text_of(current) => Agreement::Given,
        Some(_) => Agreement::Outdated,
    }
}
