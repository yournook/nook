//! The conversation of a lead stays, and the next talk goes on in it.

use nook_protocol::event::ProcessGroupStarted;

use super::groups::{self, Group};
use crate::records::task::TaskId;
use crate::records::task_log::Step;
use crate::repository::project::{ProjectName, Registry};
use crate::run::lead::Record;
use crate::system::boot::boot_id;
use crate::system::error::describe;
use crate::system::paths::NookDir;
use crate::system::start_time::StartTime;

const NO_TASK: Option<TaskId> = None;

pub(super) fn find(nook: &NookDir, registry: &Registry, boot: Option<&str>) -> Vec<Group> {
    let projects = registry.projects().map(|project| project.name);
    let found = projects.filter_map(|project| {
        let record = Record::read(&nook.lead_record(&project)).inspect_err(|error| {
            tracing::error!(%project, error = describe(error), "could not look after a lead");
        });
        group_of(nook, &project, &record.ok()??.process?, boot)
    });
    found.collect()
}

/// `None` if it was in another `boot`.
fn group_of(
    nook: &NookDir,
    project: &ProjectName,
    ran: &ProcessGroupStarted,
    boot: Option<&str>,
) -> Option<Group> {
    let here = Some(ran).filter(|it| boot.is_none_or(|boot| boot == it.boot_id))?;
    // The environment of a lead proves nothing, because it is that of the person. No process has
    // this directory in its own.
    let dir = nook.lead(project);
    Group::new((NO_TASK, Step::Agent), here.leader(), &dir)
}

/// Stops only what is proven to be the program that `ran`. Returns what may still run after that.
pub(crate) async fn stop_left(
    nook: &NookDir,
    project: &ProjectName,
    ran: &ProcessGroupStarted,
) -> Option<String> {
    let boot = boot_id().ok();
    let mut left = group_of(nook, project, ran, boot.as_deref());
    let time = StartTime::begin().to_stop();
    groups::stop(left.iter_mut().collect(), boot.is_some(), time).await;
    left?.still_runs(NO_TASK)
}

#[cfg(test)]
mod tests;
