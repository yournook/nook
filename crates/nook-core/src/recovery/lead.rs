//! The programs that the leads of an earlier daemon had.
//!
//! They are stopped together with the steps of the tasks. What the lead changed is looked at later,
//! once a scheduler is there, see
//! [`look_after_leads`](crate::scheduler::Scheduler::look_after_leads). Until then, the record says
//! that the program ran, so that a daemon that is killed too leaves that to the next one.

use super::groups::Group;
use crate::error::describe;
use crate::event::ProcessGroupStarted;
use crate::lead::record::Record;
use crate::paths::NookDir;
use crate::project::ProjectName;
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
        let here = Some(ran).filter(|it| boot.is_none_or(|boot| boot == it.boot_id));
        // As the program has it in its environment.
        let copy = canonical(&nook.lead_copy(&project));
        // Its environment also has the number that a trial has, because it has none of a task.
        let group = |leader| Group::new((NO_TASK, Step::Agent), leader, Whose::Trial, &copy);
        let leaders = here.into_iter().flat_map(ProcessGroupStarted::leaders);
        let groups = leaders.filter_map(group).collect();
        Some(Orphan {
            project,
            record,
            groups,
        })
    });
    orphans.collect()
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
        self.record.say(match still_runs {
            Some(why) => format!(
                "The daemon of Nook ended unexpectedly while the program of the lead ran, and {why}. \
                 Nook could not prove that this is the program, or could not stop it."
            ),
            None => "The daemon of Nook ended unexpectedly, and the program of the lead with it."
                .to_owned(),
        });
        if let Some(talk) = &mut self.record.talk {
            // One whose hook never told anything can have got a message.
            talk.has_message |= talk.transcript.is_none();
        }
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
