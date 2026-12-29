//! Making a task that the person has asked their lead for.
//!
//! The lead asks with the secret of its program. [`Seat::alone`](crate::lead::seat::Seat::alone) is
//! held until the task is recorded, so the conversation is not cleared and the project not removed
//! meanwhile. The event that creates the task has the ID of the call. So the same call finds its task
//! again, also after a daemon that was killed before it answered.

use super::hear::alone_with;
use super::kept::no_talk;
use super::{Scheduler, describe};
use crate::Error;
use crate::event::ByLead;
use crate::lead::decide::{check_prompt, may_make_task};
use crate::lead::program::Program;
use crate::lead::protocol::{AddedTask, AskedTask, LeadTask};
use crate::lead::record::Record;
use crate::operation::{is_id, unknown_secret};
use crate::project::{ProjectName, Registry};
use crate::scheduler::{NewTask, Work};
use crate::task::{Task, TaskTitle};

impl Scheduler {
    /// Makes the task `asked` for the lead whose program has the hook secret `secret`, or finds the one
    /// that this call has made before.
    ///
    /// # Errors
    ///
    /// Fails if no lead that runs now has this secret, if it may make no task now, if the project is
    /// not the one of the lead, if the title or the prompt cannot be taken, and as
    /// [`request`](Self::request) does. No task was made then.
    pub(crate) async fn add_lead_task(
        &self,
        secret: &str,
        asked: AskedTask,
    ) -> Result<AddedTask, Error> {
        let lead = self.0.leads.with_secret(secret);
        let (project, seat, program) = lead.ok_or_else(unknown_secret)?;
        let alone = alone_with(&seat, &program).await;
        let alone = alone.ok_or_else(unknown_secret)?;
        self.blocking(move |this| {
            let _alone = alone;
            this.add_lead_task_now(&project, &program, asked)
        })
        .await
    }

    fn add_lead_task_now(
        &self,
        name: &ProjectName,
        program: &Program,
        asked: AskedTask,
    ) -> Result<AddedTask, Error> {
        let AskedTask {
            call,
            project_name,
            title,
            prompt,
        } = asked;
        if !is_id(&call) {
            return Err(Error::other("the ID of the call is none"));
        }
        let record = Record::read(&self.0.nook.lead_record(name))?;
        let conversation = { record.talk.as_ref() }.ok_or_else(|| no_talk(&record))?;
        let conversation = conversation.number;
        let registry = Registry::load(&self.0.nook)?;
        let registered = registry.find_by_name(name)?;
        let label = registry.label(&registered);
        let answer = |task: &Task| AddedTask {
            task: LeadTask::new(name, &label, task),
            reason: task.reason.clone(),
        };

        // It counts already, and the turn that asked for it can be over by now.
        let tasks = self.open_store(name)?.tasks()?;
        let made = tasks.iter().find(|task| {
            let by_lead = task.by_lead.as_ref();
            by_lead.is_some_and(|it| it.conversation == conversation && it.call == call)
        });
        if let Some(made) = made {
            return Ok(answer(made));
        }

        may_make_task(program.is_heard(), program.made())?;
        let is_own = |asked: &str| {
            let now = [&*label, registered.display_name.as_str()];
            // The lead was told the name that the project had when it started. Another one can have
            // taken that since.
            let before = [name.as_str(), program.project.display_name.as_str()];
            let is_of_another = || {
                let mut projects = registry.projects();
                projects.any(|it| {
                    let names = [it.name.as_str(), it.display_name.as_str()];
                    it.name != *name && names.contains(&asked)
                })
            };
            now.contains(&asked) || (before.contains(&asked) && !is_of_another())
        };
        if let Some(other) = project_name.filter(|it| !is_own(it)) {
            return Err(Error::other(format!(
                "the lead of {label} makes tasks only for this project, and not for {other:?}"
            )));
        }
        let title: TaskTitle = title.parse()?;
        check_prompt(&prompt)?;
        let new = NewTask {
            title: Some(title),
            ..NewTask::new(name.clone(), Work::Prompt(prompt))
        };
        let by_lead = ByLead {
            project: name.clone(),
            label: label.clone(),
            conversation,
            call,
        };
        let task = self.request_by(new, None, Some(Box::new(by_lead)))?;
        program.has_made_one();
        Ok(answer(&task))
    }

    /// The tasks that the lead of `project` has made in the `conversation` with this number, also if that
    /// is over.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, and if its tasks cannot be read.
    pub(crate) async fn lead_tasks(
        &self,
        project: ProjectName,
        conversation: u32,
    ) -> Result<Vec<LeadTask>, Error> {
        self.blocking(move |this| this.lead_tasks_now(&project, conversation))
            .await
    }

    fn lead_tasks_now(
        &self,
        project: &ProjectName,
        conversation: u32,
    ) -> Result<Vec<LeadTask>, Error> {
        let registry = Registry::load(&self.0.nook)?;
        let label = registry.label(&registry.find_by_name(project)?);
        let tasks = self.open_store(project)?.tasks()?;
        let is_of_it = |task: &&Task| {
            let by_lead = task.by_lead.as_ref();
            by_lead.is_some_and(|it| it.conversation == conversation)
        };
        let made = tasks.iter().filter(is_of_it);
        Ok(made.map(|it| LeadTask::new(project, &label, it)).collect())
    }

    /// Like [`lead_tasks`](Self::lead_tasks). If nobody can tell, `said` gets a sentence about that,
    /// because a lead goes on without them.
    pub(super) fn tasks_of_lead(
        &self,
        project: &ProjectName,
        conversation: u32,
        said: &mut Vec<String>,
    ) -> Vec<LeadTask> {
        let tasks = self.lead_tasks_now(project, conversation);
        tasks.unwrap_or_else(|error| {
            said.push(format!(
                "Nook cannot tell now which tasks the lead has made: {}.",
                describe(&error)
            ));
            Vec::new()
        })
    }
}

#[cfg(test)]
mod tests;
