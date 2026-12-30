//! The project or the group whose board was open last, which `nook` shows first where the
//! current directory does not choose a project, and the groups that are folded.
//!
//! Every terminal UI writes it when another board is opened or a group is folded, so of
//! several that are open the last one that changed something wins. On the board of a group,
//! the project of the chosen card is written with it, and once more when the UI is left, but
//! not at each step between the cards. Each machine has other projects, so there is a file
//! for each.

use std::fs;
use std::path::{Path, PathBuf};

use nook_client::Address;
use nook_protocol::paths::NookDir;
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::GroupId;

/// What a terminal UI begins with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Last {
    /// The project whose board was open, or that of the chosen card on the board of a group,
    /// which is shown if that group is gone.
    pub(crate) project: ProjectName,
    /// The group whose board was open, if it was not that of a project.
    pub(crate) group: Option<GroupId>,
    pub(crate) folded: Vec<GroupId>,
}

/// The file in `nook` for the projects of the daemon at `address`.
pub(crate) fn file(nook: &NookDir, address: &Address) -> PathBuf {
    match address {
        Address::Local(_) => nook.last_project(),
        Address::Ssh(host) => nook.last_project_on(&host.to_string()),
    }
}

/// What was saved last in `file`, also if it was removed since. A file that cannot be read is
/// like none, because all that is lost is where to begin. The first line is the project, which
/// is all that there was before there were groups. A line that is not known is left out.
pub(crate) fn load(file: &Path) -> Option<Last> {
    let text = fs::read_to_string(file).ok()?;
    let mut lines = text.trim().lines();
    let mut last = Last {
        project: lines.next()?.trim().parse().ok()?,
        group: None,
        folded: Vec::new(),
    };
    for line in lines {
        match line.split_once(' ').map(|(key, id)| (key, id.parse())) {
            Some(("group", Ok(id))) => last.group = Some(id),
            Some(("folded", Ok(id))) => last.folded.push(id),
            _ => {}
        }
    }
    Some(last)
}

/// Saves `last`. Nothing is said if that fails, for the same reason.
pub(crate) fn save(file: &Path, last: &Last) {
    let group = last.group.iter().map(|id| format!("group {id}\n"));
    let folded = last.folded.iter().map(|id| format!("folded {id}\n"));
    let more: String = group.chain(folded).collect();
    let _ = fs::write(file, format!("{}\n{more}", last.project));
}

/// Saves `last` in place of `before`. If another terminal UI has saved something else
/// meanwhile, that stays, because it opened a board later.
pub(crate) fn replace(file: &Path, before: &Last, last: &Last) {
    if load(file).as_ref() == Some(before) {
        save(file, last);
    }
}

#[cfg(test)]
mod tests;
