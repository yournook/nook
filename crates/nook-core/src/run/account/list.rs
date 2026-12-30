//! Making the list of the accounts for clients. Nothing in it is about a login.

use nook_agent::Kind;

use super::file::File;
use super::{AccountKey, DEFAULT};
use crate::Error;

pub use nook_protocol::account::list::*;

/// The accounts in `file`, of which no agent uses one. One that `is_changing` now is there
/// only if it can be used.
pub(super) fn reports(
    file: &File,
    is_changing: impl Fn(AccountKey) -> bool,
) -> Result<Vec<AccountReport>, Error> {
    let mut accounts = Vec::new();
    for kind in Kind::all().filter(|kind| kind.login().is_some()) {
        let chosen = file.chosen(kind)?.map(|it| it.id);
        let named = file.of(kind).map(|it| {
            let is_left_over = it.unfinished.is_some();
            (Some(it.id), it.name.as_str(), is_left_over)
        });
        let named = named.filter(|&(id, _, is_left_over)| {
            !is_left_over || !is_changing(AccountKey { kind, id })
        });
        let all = [(None, DEFAULT, false)].into_iter().chain(named);
        accounts.extend(all.map(|(id, name, is_left_over)| AccountReport {
            key: AccountKey { kind, id },
            name: name.to_owned(),
            is_chosen: chosen == id,
            running: 0,
            is_left_over,
        }));
    }
    Ok(accounts)
}
