//! Making a task that the person has asked their lead for.
//!
//! The lead asks with the secret of its program. [`Seat::alone`](crate::lead::seat::Seat::alone) is
//! held until the task is recorded, so the conversation is not cleared and the project not removed
//! meanwhile. A project can leave the group though, and whoever creates the task looks at that. The
//! event that does has the ID of the call. So the same call finds its task again, also after a daemon
//! that was killed before it answered.

use std::time::SystemTime;

use super::hear::alone_with;
use super::kept::no_talk;
use super::{Scheduler, describe};
use crate::Error;
use crate::event::ByLead;
use crate::lead::decide::{check_prompt, may_make_task};
use crate::lead::key::{LeadKey, Owner};
use crate::lead::program::Program;
use crate::lead::protocol::{AddedTask, AskedTask, LeadTask};
use crate::lead::record::{Known, Record};
use crate::operation::{is_id, unknown_secret};
use crate::project::{ProjectName, Registry};
use crate::reach::Reached;
use crate::scheduler::{NewTask, Work};
use crate::task::{Task, TaskTitle};

impl Scheduler {
    /// Makes the task `asked` for the lead whose program has the hook secret `secret`, or finds the one
    /// that this call has made before.
    ///
    /// # Errors
    ///
    /// Fails if no lead that runs now has this secret, if it may make no task now, if the project is
    /// not one of the lead, if the title or the prompt cannot be taken, and as
    /// [`request`](Self::request) does. No task was made then.
    pub(crate) async fn add_lead_task(
        &self,
        secret: &str,
        asked: AskedTask,
    ) -> Result<AddedTask, Error> {
        let lead = self.0.leads.with_secret(secret);
        let (lead, seat, program) = lead.ok_or_else(unknown_secret)?;
        let alone = alone_with(&seat, &program).await;
        let alone = alone.ok_or_else(unknown_secret)?;
        self.blocking(move |this| {
            let _alone = alone;
            this.add_lead_task_now(&lead, &program, asked)
        })
        .await
    }

    fn add_lead_task_now(
        &self,
        lead: &LeadKey,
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
        let record = Record::read(&self.0.nook.lead_record(lead))?;
        let last = { record.talk.as_ref() }.ok_or_else(|| no_talk(lead, &record))?;
        let conversation = last.number;
        let registry = Registry::load(&self.0.nook)?;
        let mut owner = lead.owner(&registry)?;
        let has_others = owner.projects.len() > 1;
        // One that has joined since is there from the next start on, and only in the others is this
        // call looked for.
        let is_known = |it: &Reached| last.projects.iter().any(|known| known.name == it.name);
        owner.projects.retain(is_known);

        // It counts already, and the turn that asked for it can be over by now.
        let mut unread = Vec::new();
        for (project, label) in projects_of(lead, &last.projects) {
            let tasks = match self.open_store(&project).and_then(|it| it.tasks()) {
                Ok(tasks) => tasks,
                Err(error) => {
                    unread.push((project, error));
                    continue;
                }
            };
            let made = tasks
                .iter()
                .find(|task| is_by(task, lead, conversation) && has_call(task, &call));
            if let Some(made) = made {
                let label = { owner.projects.iter() }
                    .find(|it| it.name == project)
                    .map_or(label, |it| it.label.clone());
                return Ok(AddedTask {
                    task: LeadTask::new(&project, &label, made),
                    reason: made.reason.clone(),
                });
            }
        }

        may_make_task(program.is_heard(), program.made())?;
        let project = match project_name {
            Some(asked) => find(lead, &owner, &registry, program, &last.projects, &asked)?,
            None => the_only_one(lead, &owner)?,
        };
        // This call can have made it there already. The other projects do not matter for that, because
        // the same call names the same project.
        let is_it = |(name, _): &(ProjectName, Error)| *name == project.name;
        if let Some((_, error)) = unread.into_iter().find(is_it) {
            return Err(error);
        }
        let title: TaskTitle = title.parse()?;
        check_prompt(&prompt)?;
        let new = NewTask {
            title: Some(title),
            ..NewTask::new(project.name.clone(), Work::Prompt(prompt))
        };
        let by_lead = ByLead {
            lead: lead.clone(),
            label: owner.label.clone(),
            conversation,
            call,
        };
        let task = self.request_by(new, None, Some(Box::new(by_lead)))?;
        program.has_made_one();
        let mut reason = task.reason.clone();
        // Only a group can have others.
        if has_others && task.reach.is_none() {
            reason.push_str(
                "; its agent reads only its own project, because Nook cannot give the others to an \
                 agent of its kind",
            );
        }
        Ok(AddedTask {
            task: LeadTask::new(&project.name, &project.label, &task),
            reason,
        })
    }

    /// The tasks that `lead` has made in the `conversation` with this number, also if that is over or
    /// its group is gone. With them comes each project whose tasks cannot be read, and why.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, and if nobody can tell which projects there are.
    pub(crate) async fn lead_tasks(
        &self,
        lead: LeadKey,
        conversation: u32,
    ) -> Result<(Vec<LeadTask>, Vec<String>), Error> {
        self.blocking(move |this| {
            let record = Record::read(&this.0.nook.lead_record(&lead))?;
            let talk = record.talk.filter(|talk| talk.number == conversation);
            let knows = talk.map_or_else(Vec::new, |talk| talk.projects);
            let mut unread = Vec::new();
            let made = this.lead_tasks_now(&lead, conversation, &knows, |label, error| {
                unread.push(format!("{label}: {}", describe(&error)));
            })?;
            Ok((made, unread))
        })
        .await
    }

    /// The conversation `knows` these projects, if that is known. One that is over can have made tasks
    /// in a project that has left the group since, so all are looked through then. `failed` gets the
    /// label of each project whose tasks cannot be read, and why. The task that was made first comes
    /// first.
    fn lead_tasks_now(
        &self,
        lead: &LeadKey,
        conversation: u32,
        knows: &[Known],
        mut failed: impl FnMut(&str, Error),
    ) -> Result<Vec<LeadTask>, Error> {
        let registry = Registry::load(&self.0.nook)?;
        if let LeadKey::Project(own) = lead {
            registry.find_by_name(own)?;
        }
        let mut made = Vec::new();
        let is_wanted = |name: &ProjectName| match lead {
            LeadKey::Project(own) => own == name,
            LeadKey::Group(_) => knows.is_empty() || knows.iter().any(|it| it.name == *name),
        };
        for project in registry.in_order_added() {
            if !is_wanted(&project.name) {
                continue;
            }
            let label = registry.label(&project);
            match self.made_in(&project.name, &label, lead, conversation) {
                Ok(tasks) => made.extend(tasks),
                Err(error) => failed(&label, error),
            }
        }
        // Each project has numbers of its own, so those say nothing about the order.
        made.sort_by_key(|(at, _)| *at);
        Ok(made.into_iter().map(|(_, task)| task).collect())
    }

    /// The tasks that `lead` has made in this project, each with when that was.
    fn made_in(
        &self,
        project: &ProjectName,
        label: &str,
        lead: &LeadKey,
        conversation: u32,
    ) -> Result<Vec<(Option<SystemTime>, LeadTask)>, Error> {
        let store = self.open_store(project)?;
        let tasks = store.tasks()?;
        let of_it = tasks.iter().filter(|it| is_by(it, lead, conversation));
        let made = of_it.map(|task| {
            let events = store.events(task.id)?;
            let at = events.first().map(|created| created.recorded_at);
            Ok((at, LeadTask::new(project, label, task)))
        });
        made.collect()
    }

    /// Like [`lead_tasks`](Self::lead_tasks). If nobody can tell, `said` gets a sentence about that,
    /// because a lead goes on without them.
    pub(super) fn tasks_of_lead(
        &self,
        lead: &LeadKey,
        conversation: u32,
        knows: &[Known],
        said: &mut Vec<String>,
    ) -> Vec<LeadTask> {
        let mut unknown = |of: &str, error: &Error| {
            let error = describe(error);
            said.push(format!(
                "Nook cannot tell now which tasks the lead has made{of}: {error}."
            ));
        };
        let tasks = self.lead_tasks_now(lead, conversation, knows, |label, error| {
            let of = match lead {
                LeadKey::Project(_) => String::new(),
                LeadKey::Group(_) => format!(" for {label}"),
            };
            unknown(&of, &error);
        });
        tasks.unwrap_or_else(|error| {
            unknown("", &error);
            Vec::new()
        })
    }
}

/// Whether `lead` has made `task` in its `conversation` with this number.
fn is_by(task: &Task, lead: &LeadKey, conversation: u32) -> bool {
    let by_lead = task.by_lead.as_ref();
    by_lead.is_some_and(|it| it.lead == *lead && it.conversation == conversation)
}

fn has_call(task: &Task, call: &str) -> bool {
    task.by_lead.as_ref().is_some_and(|it| it.call == call)
}

/// The projects in which `lead` can have made a task in a conversation that `knows` these.
fn projects_of(lead: &LeadKey, knows: &[Known]) -> Vec<(ProjectName, String)> {
    match lead {
        LeadKey::Project(own) => vec![(own.clone(), own.to_string())],
        LeadKey::Group(_) => { knows.iter() }
            .map(|it| (it.name.clone(), it.label.clone()))
            .collect(),
    }
}

/// The project that is meant if the lead names none.
fn the_only_one(lead: &LeadKey, owner: &Owner) -> Result<Reached, Error> {
    match lead {
        LeadKey::Project(_) => Ok(owner.projects[0].clone()),
        LeadKey::Group(_) => Err(Error::other(format!(
            "the lead of a group has to name the `project` of a task, one of {}",
            labels(owner)
        ))),
    }
}

/// The project of `owner` that the lead has `asked` for. What it is called now counts first, and then
/// what it was called when the `program` of the lead started, unless another project is called that now.
/// The lead goes on with the names that it `knows` from that start. So one that has gone from one project
/// to another since then is refused: the lead can mean the first one.
fn find(
    lead: &LeadKey,
    owner: &Owner,
    registry: &Registry,
    program: &Program,
    knows: &[Known],
    asked: &str,
) -> Result<Reached, Error> {
    let only = |is_it: &dyn Fn(&Reached) -> bool| {
        let mut found = owner.projects.iter().filter(|it| is_it(it));
        found.next().filter(|_| found.next().is_none()).cloned()
    };
    let is_called = |name: &ProjectName| {
        let now = registry.find_by_name(name);
        now.is_ok_and(|now| now.display_name.as_str() == asked)
    };
    let was_shown = |name: &ProjectName| {
        let mut before = program.projects.iter();
        before.any(|it| it.name == *name && it.display_name.as_str() == asked)
            || knows.iter().any(|it| it.name == *name && it.label == asked)
    };
    let was_called = |name: &ProjectName| name.as_str() == asked || was_shown(name);
    let is_of_another = |name: &ProjectName| {
        let mut projects = registry.projects();
        projects.any(|it| {
            it.name != *name && [it.name.as_str(), it.display_name.as_str()].contains(&asked)
        })
    };
    let found = only(&|it| it.label == asked)
        .or_else(|| only(&|it| is_called(&it.name)))
        .or_else(|| only(&|it| was_called(&it.name) && !is_of_another(&it.name)))
        .ok_or_else(|| {
            Error::other(match lead {
                LeadKey::Project(_) => format!(
                    "the lead of {} makes tasks only for this project, and not for {asked:?}",
                    owner.label
                ),
                LeadKey::Group(_) => format!(
                    "no project that you read in the group {} is called {asked:?}, or more than one \
                     is; name one of {}",
                    owner.label,
                    labels(owner)
                ),
            })
        })?;
    let was_another = |it: &Reached| it.name != found.name && was_shown(&it.name);
    if let Some(other) = owner.projects.iter().find(|it| was_another(it)) {
        return Err(Error::other(format!(
            "no task was made, because the project that was called {asked:?} when you started is called \
             {:?} now, and another one is called {asked:?}. Tell the person that. After they have ended \
             your program, for example with /exit, and started it again, you know the new names",
            other.label
        )));
    }
    Ok(found)
}

fn labels(owner: &Owner) -> String {
    let labels = owner.projects.iter().map(|it| format!("{:?}", it.label));
    labels.collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
pub(super) mod tests;
