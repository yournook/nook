//! What goes on in a terminal of the person if the daemon is killed. The shell gets a hangup then, but
//! a program can ignore it, as under `nohup`. It works in a worktree that the next daemon may remove,
//! so it has to end first.

use std::fs;
use std::path::{Path, PathBuf};

use nook_protocol::event::ProcessGroupStarted;

use super::groups::Group;
use crate::Error;
use crate::records::task::TaskId;
use crate::records::task_log::Step;
use crate::system::paths::NookDir;
use crate::system::private;

const NO_TASK: Option<TaskId> = None;

pub(super) struct Found {
    record: PathBuf,
    /// What the shell led, unless it is over for sure.
    pub(super) shell: Option<Group>,
}

/// Has to come before anybody can type in the terminal.
pub(crate) fn record(nook: &NookDir, started: &ProcessGroupStarted) -> Result<(), Error> {
    let file = nook.terminal_record(started.pgid);
    let text = serde_json::to_vec(started).expect("names and numbers are valid JSON");
    private::create_parent(&file)
        .and_then(|()| private::replace(&file, &text))
        .map_err(|error| Error::failed(format!("could not write {}", file.display()), error))
}

/// Once nothing of it runs anymore.
pub(crate) fn forget(nook: &NookDir, pgid: u32) {
    remove(&nook.terminal_record(pgid));
}

fn remove(record: &Path) {
    if let Err(error) = fs::remove_file(record) {
        // The next daemon finds that it is over.
        tracing::warn!(%error, "could not delete {}", record.display());
    }
}

pub(super) fn find(nook: &NookDir, boot: Option<&str>) -> Vec<Found> {
    let dir = nook.terminals();
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        // Most often, no terminal was open yet.
        Err(error) => {
            tracing::debug!(%error, "there are no terminals to look after in {}", dir.display());
            return Vec::new();
        }
    };
    let found = entries.filter_map(|entry| {
        let record = entry.ok()?.path();
        let text = fs::read(&record).inspect_err(|error| {
            tracing::error!(%error, "could not read {}", record.display());
        });
        // A daemon that was killed while it wrote one leaves a part of it, and nobody had typed.
        let started = serde_json::from_slice::<ProcessGroupStarted>(&text.ok()?).ok();
        let here = started.filter(|it| boot.is_none_or(|boot| boot == it.boot_id));
        // The environment proves nothing, because it is that of the person. No process has this
        // directory in its own.
        let shell = here.and_then(|it| Group::new((NO_TASK, Step::Agent), it.leader(), &dir));
        Some(Found { record, shell })
    });
    found.collect()
}

/// The caller has stopped what it could. What may still run is looked at again by the next daemon.
pub(super) fn forget_over(found: &[Found]) {
    for Found { record, shell } in found {
        match shell.as_ref().and_then(|shell| shell.still_runs(NO_TASK)) {
            None => remove(record),
            Some(why) => {
                tracing::warn!(why, "something of a terminal of an earlier daemon is left");
            }
        }
    }
}

#[cfg(test)]
mod tests;
