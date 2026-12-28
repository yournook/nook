//! The programs that the leads of an earlier daemon had.
//!
//! They are stopped together with the steps of the tasks. What the lead changed is looked at later,
//! once a scheduler is there, see
//! [`look_after_leads`](crate::scheduler::Scheduler::look_after_leads). Until then, the record says
//! that the program ran, so that a daemon that is killed too leaves that to the next one.

use super::boot_id;
use super::groups::{self, Group};
use crate::error::describe;
use crate::event::ProcessGroupStarted;
use crate::lead::record::Record;
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::start_time::StartTime;
use crate::task::TaskId;
use crate::task_dir::Whose;
use crate::task_log::Step;
use crate::worktree::canonical;

/// What a lead belongs to, which is no task.
const NO_TASK: Option<TaskId> = None;

/// A lead whose program ran when the earlier daemon ended.
pub(super) struct Orphan {
    project: ProjectName,
    record: Record,
    /// What may still run of the program.
    pub(super) groups: Vec<Group>,
}

/// The leads whose program ran, also those of removed projects. A program that ran in another `boot`
/// does not run anymore.
pub(super) fn find(nook: &NookDir, boot: Option<&str>) -> Vec<Orphan> {
    let records = Record::read_all(nook).into_iter();
    let orphans = records.filter_map(|(project, record)| {
        let ran = record.talk.as_ref()?.process.as_ref()?;
        let groups = groups_of(nook, &project, ran, boot);
        Some(Orphan {
            project,
            record,
            groups,
        })
    });
    orphans.collect()
}

/// The groups that the program of the lead of `project` `ran` in, unless that was in another `boot`.
fn groups_of(
    nook: &NookDir,
    project: &ProjectName,
    ran: &ProcessGroupStarted,
    boot: Option<&str>,
) -> Vec<Group> {
    let here = Some(ran).filter(|it| boot.is_none_or(|boot| boot == it.boot_id));
    // As the program has it in its environment.
    let copy = canonical(&nook.lead_copy(project));
    // Its environment also has the number that a trial has, because it has none of a task.
    let group = |leader| Group::new((NO_TASK, Step::Agent), leader, Whose::Trial, &copy);
    let leaders = here.into_iter().flat_map(ProcessGroupStarted::leaders);
    leaders.filter_map(group).collect()
}

/// Stops what is left of the program of the lead of `project`, which `ran` there and is over as far as
/// Nook knows, if that is proven to be the program. Returns what may still run after that.
pub(crate) async fn stop_left(
    nook: &NookDir,
    project: &ProjectName,
    ran: &ProcessGroupStarted,
) -> Option<String> {
    let boot = boot_id().ok();
    let mut left = groups_of(nook, project, ran, boot.as_deref());
    let time = StartTime::begin().to_stop();
    groups::stop(left.iter_mut().collect(), boot.is_some(), time).await;
    left.iter().find_map(|group| group.still_runs(NO_TASK))
}

/// What may still run now of that program, as [`stop_left`] would say it. This stops nothing.
pub(crate) async fn look_left(
    nook: &NookDir,
    project: &ProjectName,
    ran: &ProcessGroupStarted,
) -> Option<String> {
    let mut left = groups_of(nook, project, ran, boot_id().ok().as_deref());
    groups::look_at(left.iter_mut().collect()).await;
    left.iter().find_map(|group| group.still_runs(NO_TASK))
}

impl Orphan {
    /// Notes what a person is told with the next talk.
    pub(super) fn note(mut self, nook: &NookDir) {
        let still_runs = { self.groups.iter() }.find_map(|group| group.still_runs(NO_TASK));
        tracing::warn!(
            project = self.project.as_str(),
            still_runs,
            "an earlier daemon ended while the program of a lead ran"
        );
        let Some(talk) = &mut self.record.talk else {
            unreachable!("its program is recorded there");
        };
        if std::mem::replace(&mut talk.is_over, true) {
            return;
        }
        // One whose hook never told anything can have got a message.
        talk.has_message |= talk.transcript.is_none();
        // What still runs is not in it, because that can be over once a person reads it. Until then,
        // each talk is refused and names it.
        self.record.say(match still_runs {
            Some(_) => "The daemon of Nook ended unexpectedly while the program of the lead ran.",
            None => "The daemon of Nook ended unexpectedly, and the program of the lead with it.",
        });
        if let Err(error) = self.record.write(&nook.lead_record(&self.project)) {
            tracing::error!(
                project = self.project.as_str(),
                error = describe(&error),
                "could not record that the program of a lead has ended"
            );
        }
    }
}

#[cfg(test)]
mod tests;
