//! The conversation of a lead stays, and the next talk goes on in it.

use std::{fs, io};

use nook_protocol::event::ProcessGroupStarted;
use nook_protocol::lead::LeadOf;

use super::groups::{self, Group};
use crate::records::task::TaskId;
use crate::records::task_log::Step;
use crate::repository::project::Registry;
use crate::run::lead::{Record, forget};
use crate::system::boot::boot_id;
use crate::system::error::describe;
use crate::system::paths::NookDir;
use crate::system::start_time::StartTime;

const NO_TASK: Option<TaskId> = None;

/// One whose record can be read.
pub(super) struct Found {
    of: LeadOf,
    /// The program, unless it is over for sure.
    pub(super) program: Option<Group>,
}

/// Also those of groups that are gone, because a daemon can be killed while it removes one.
pub(super) fn find(nook: &NookDir, registry: &Registry, boot: Option<&str>) -> Vec<Found> {
    let projects = registry
        .projects()
        .map(|project| LeadOf::Project(project.name));
    let all = projects.chain(of_groups(nook));
    let found = all.filter_map(|of| {
        let record = Record::read(&nook.lead_record(&of)).inspect_err(|error| {
            tracing::error!(%of, error = describe(error), "could not look after a lead");
        });
        let ran = record.ok()?.and_then(|record| record.process);
        let program = ran.and_then(|ran| group_of(nook, &of, &ran, boot));
        Some(Found { of, program })
    });
    found.collect()
}

fn of_groups(nook: &NookDir) -> Vec<LeadOf> {
    let dir = nook.group_leads();
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            tracing::error!(%error, "could not look after the leads in {}", dir.display());
            return Vec::new();
        }
    };
    let names = entries.filter_map(|entry| entry.ok()?.file_name().into_string().ok());
    let ids = names.filter_map(|name| name.parse().ok());
    ids.map(LeadOf::Group).collect()
}

/// Ends the conversation with each of `found` that leads a group that is gone. The caller has
/// stopped their programs.
pub(super) fn forget_of_gone(nook: &NookDir, registry: &Registry, found: &[Found]) {
    let groups = registry.groups();
    for Found { of, program } in found {
        let LeadOf::Group(id) = of else {
            continue;
        };
        let program = program.as_ref();
        let may_run = program.is_some_and(|program| program.still_runs(NO_TASK).is_some());
        if may_run || groups.iter().any(|group| group.id == *id) {
            continue;
        }
        if let Err(error) = forget(nook, of) {
            tracing::error!(%of, error = describe(&error), "could not delete what is left of a lead");
        }
    }
}

/// `None` if it was in another `boot`.
fn group_of(
    nook: &NookDir,
    of: &LeadOf,
    ran: &ProcessGroupStarted,
    boot: Option<&str>,
) -> Option<Group> {
    let here = Some(ran).filter(|it| boot.is_none_or(|boot| boot == it.boot_id))?;
    // The environment of a lead proves nothing, because it is that of the person. No process has
    // this directory in its own.
    let dir = nook.lead(of);
    Group::new((NO_TASK, Step::Agent), here.leader(), &dir)
}

/// Stops only what is proven to be the program that `ran`. Returns what may still run after that.
pub(crate) async fn stop_left(
    nook: &NookDir,
    of: &LeadOf,
    ran: &ProcessGroupStarted,
) -> Option<String> {
    let boot = boot_id().ok();
    let mut left = group_of(nook, of, ran, boot.as_deref());
    let time = StartTime::begin().to_stop();
    groups::stop(left.iter_mut().collect(), boot.is_some(), time).await;
    left?.still_runs(NO_TASK)
}

#[cfg(test)]
mod tests;
