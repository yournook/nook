//! The conversation of a lead stays, and the next talk goes on in it.

use nook_protocol::event::ProcessGroupStarted;
use nook_protocol::lead::LeadOf;

use super::groups::{self, Group};
use crate::records::task::TaskId;
use crate::records::task_log::Step;
use crate::repository::project::Registry;
use crate::run::lead::Record;
use crate::system::boot::boot_id;
use crate::system::error::describe;
use crate::system::paths::NookDir;
use crate::system::start_time::StartTime;

const NO_TASK: Option<TaskId> = None;

pub(super) fn find(nook: &NookDir, registry: &Registry, boot: Option<&str>) -> Vec<Group> {
    let leads = registry
        .projects()
        .map(|project| LeadOf::Project(project.name));
    let found = leads.filter_map(|of| {
        let record = Record::read(&nook.lead_record(&of)).inspect_err(|error| {
            tracing::error!(%of, error = describe(error), "could not look after a lead");
        });
        group_of(nook, &of, &record.ok()??.process?, boot)
    });
    found.collect()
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
