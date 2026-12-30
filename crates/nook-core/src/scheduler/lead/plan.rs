//! The plans that a lead drafts, and what the person decides about them, see [`crate::lead::plan`].
//!
//! The lead only drafts, with the secret of its program and while it answers a message. That the person
//! agrees comes from a client of theirs, and the daemon refuses it from every process of an agent.

use super::add_task::{find, the_only_one};
use super::hear::alone_with;
use super::kept::no_talk;
use super::{Scheduler, describe};
use crate::Error;
use crate::event::ByLead;
use crate::issue::Issue;
use crate::lead::copy::conversations;
use crate::lead::decide::{check_prompt, may_make_task};
use crate::lead::key::LeadKey;
use crate::lead::plan::{self, Draft};
use crate::lead::program::Program;
use crate::lead::protocol::{AskedPlan, LeadPlan, PlanState};
use crate::lead::record::Record;
use crate::operation::{is_id, unknown_secret};
use crate::project::Registry;
use crate::protocol::Response;
use crate::scheduler::{Field, Mistake, RequestedTask};
use crate::task_file::TaskFile;
use crate::text::one_line;
use crate::worktree::is_gone;

/// Who is told of the plans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum To {
    Person,
    Lead,
}

impl Scheduler {
    /// Keeps the plan `asked` of the lead whose program has the hook secret `secret`, or finds the one
    /// that this call has made before. No task is made.
    ///
    /// # Errors
    ///
    /// Fails as [`add_lead_task`](Self::add_lead_task) does, and with every mistake in the plan. No plan
    /// is kept then.
    pub(crate) async fn draft_lead_plan(
        &self,
        secret: &str,
        asked: AskedPlan,
    ) -> Result<LeadPlan, Error> {
        let lead = self.0.leads.with_secret(secret);
        let (lead, seat, program) = lead.ok_or_else(unknown_secret)?;
        let alone = alone_with(&seat, &program).await;
        let alone = alone.ok_or_else(unknown_secret)?;
        self.blocking(move |this| {
            let _alone = alone;
            this.draft_lead_plan_now(&lead, &program, asked)
        })
        .await
    }

    fn draft_lead_plan_now(
        &self,
        lead: &LeadKey,
        program: &Program,
        asked: AskedPlan,
    ) -> Result<LeadPlan, Error> {
        let AskedPlan {
            call,
            project_name,
            toml,
        } = asked;
        if !is_id(&call) {
            return Err(Error::other("the ID of the call is none"));
        }
        let record = Record::read(&self.0.nook.lead_record(lead))?;
        let talk = record.talk.as_ref();
        let last = talk.ok_or_else(|| no_talk(lead, &record))?;
        let file = self.0.nook.lead_plans(lead, last.number);
        let mut drafts = plan::read(&file)?;
        // It counts already, and the turn that asked for it can be over by now.
        let known = plan::all(&drafts).find(|(_, draft)| draft.call == call);
        if let Some((number, _)) = known {
            return self.plan_of(lead, last.number, &drafts, number);
        }
        may_make_task(
            program.hears_messages(),
            program.hears_ends(),
            program.made(),
        )?;
        let registry = Registry::load(&self.0.nook)?;
        let mut owner = lead.owner(&registry)?;
        // One that has joined since is there from the next start on.
        owner
            .projects
            .retain(|it| last.projects.iter().any(|known| known.name == it.name));
        let project = match project_name {
            Some(asked) => find(lead, &owner, &registry, &last.projects, &asked)?,
            None => the_only_one(lead, &owner)?,
        };
        let draft = Draft {
            call,
            project: project.name,
            toml,
            is_turned_down: false,
        };
        let checked = self.request_plan(lead, last.number, &draft, &[], true)?;
        drafts.push(draft);
        plan::write(&file, &drafts)?;
        program.has_made_one();
        let number = u32::try_from(drafts.len()).unwrap_or(u32::MAX);
        let mut plan = self.plan_of(lead, last.number, &drafts, number)?;
        if let Response::TasksRequested { tasks } = checked {
            plan.limits = tasks.iter().filter_map(RequestedTask::limit).collect();
        }
        Ok(plan)
    }

    /// The plan of `lead` with this `number` in this `conversation`, or in the one that goes on, or, if
    /// none does, in the last one that has plans. Without a number, the first one that waits for the
    /// person, or else the last one.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, group, conversation, or plan, if the conversation was about an
    /// earlier project of the same name, and if nobody can tell how the plan stands.
    pub(crate) async fn lead_plan(
        &self,
        lead: LeadKey,
        conversation: Option<u32>,
        number: Option<u32>,
    ) -> Result<LeadPlan, Error> {
        self.blocking(move |this| {
            lead.owner(&Registry::load(&this.0.nook)?)?;
            let conversation = match conversation {
                Some(conversation) => conversation,
                None => this.last_conversation(&lead)?,
            };
            let drafts = this.drafts_in(&lead, conversation)?;
            if let Some(number) = number {
                return this.plan_of(&lead, conversation, &drafts, number);
            }
            let mut last = Err(no_plan(conversation, None));
            for (number, _) in plan::all(&drafts) {
                // One that nobody can look at now hides no other.
                last = this.plan_of(&lead, conversation, &drafts, number);
                if last.as_ref().is_ok_and(|it| it.state == PlanState::Open) {
                    break;
                }
            }
            last
        })
        .await
    }

    /// The number of the conversation of `lead` that goes on, or of the last one that has plans.
    fn last_conversation(&self, lead: &LeadKey) -> Result<u32, Error> {
        let mut record = Record::read(&self.0.nook.lead_record(lead))?;
        // A start that failed can still be there, such as after the disk was full.
        record.take_back();
        let talk = record.talk.as_ref().filter(|_| !record.is_removed);
        if let Some(talk) = talk {
            return Ok(talk.number);
        }
        let last = self.last_with_plans(lead, &record)?;
        last.ok_or_else(|| no_talk(lead, &record))
    }

    /// The number of the last conversation with `lead` that has plans, before the one that goes on if
    /// one does.
    fn last_with_plans(&self, lead: &LeadKey, record: &Record) -> Result<Option<u32>, Error> {
        let nook = &self.0.nook;
        let talk = record.talk.as_ref();
        let mut before = conversations(nook, lead)?;
        before.retain(|it| {
            record.is_of_this_project(*it) && talk.is_none_or(|talk| *it < talk.number)
        });
        let has_plans = |it: &u32| is_gone(&nook.lead_plans(lead, *it)) != Ok(true);
        Ok(before.into_iter().rev().find(has_plans))
    }

    /// The plans that `lead` has drafted in this `conversation`.
    ///
    /// # Errors
    ///
    /// Fails if they cannot be read, and if they are for an earlier project of the same name.
    fn drafts_in(&self, lead: &LeadKey, conversation: u32) -> Result<Vec<Draft>, Error> {
        let record = Record::read(&self.0.nook.lead_record(lead))?;
        if !record.is_of_this_project(conversation) {
            return Err(Error::other(format!(
                "conversation {conversation} was about an earlier {} of the same name, which was \
                 removed, so its plans are not for this one",
                lead.kind()
            )));
        }
        plan::read(&self.0.nook.lead_plans(lead, conversation))
    }

    /// Creates all tasks of the plan of `lead` with this conversation and number, or none. With
    /// `only_check`, tells them as they would be. The person has `read` these issues that it names.
    ///
    /// # Errors
    ///
    /// Fails as [`lead_plan`](Self::lead_plan) does, if the plan was added already or another one counts
    /// instead, and with every mistake in it. That an issue has another text by now is one, and so is
    /// that the person has not read it, unless this is `only_check`.
    pub(crate) async fn add_lead_plan(
        &self,
        lead: LeadKey,
        conversation: u32,
        number: u32,
        read: Vec<Issue>,
        only_check: bool,
    ) -> Result<Response, Error> {
        self.find_registered(&lead).await?;
        // The lead can draft another one right now, which counts instead.
        let alone = self.0.leads.seat(&lead).alone().await;
        self.blocking(move |this| {
            let _alone = alone;
            let drafts = this.drafts_in(&lead, conversation)?;
            let draft = plan::numbered(&drafts, number);
            let draft = draft.ok_or_else(|| no_plan(conversation, Some(number)))?;
            if let Some(by) = plan::replaced_by(&drafts, number) {
                return Err(Error::other(format!(
                    "the lead has drafted plan {by} since, which counts instead of plan {number}; \
                     look at that one"
                )));
            }
            this.request_plan(&lead, conversation, draft, &read, only_check)
        })
        .await
    }

    /// Records that the person does not want the plan of `lead` with this `number`, unless it is not open
    /// anymore, and returns how it stands then.
    ///
    /// # Errors
    ///
    /// Fails as [`lead_plan`](Self::lead_plan) does, and if this cannot be recorded.
    pub(crate) async fn turn_down_lead_plan(
        &self,
        lead: LeadKey,
        conversation: u32,
        number: u32,
    ) -> Result<LeadPlan, Error> {
        self.find_registered(&lead).await?;
        // The lead can draft another one right now, which is in the same file.
        let alone = self.0.leads.seat(&lead).alone().await;
        self.blocking(move |this| {
            let _alone = alone;
            let file = this.0.nook.lead_plans(&lead, conversation);
            let mut drafts = this.drafts_in(&lead, conversation)?;
            let mut now = this.plan_of(&lead, conversation, &drafts, number)?;
            if now.state == PlanState::Open {
                for (it, draft) in (1..).zip(&mut drafts) {
                    draft.is_turned_down |= it == number;
                }
                plan::write(&file, &drafts)?;
                now.state = PlanState::TurnedDown;
            }
            Ok(now)
        })
        .await
    }

    /// The plans of `lead` that wait for the person, each in a sentence: those of the last conversation
    /// that is over and has plans, and those of the one that goes on, if one does. Nothing of this is
    /// recorded, because the person can decide at any time.
    pub(super) fn plans_that_wait(&self, lead: &LeadKey, record: &Record) -> Vec<String> {
        let news = |number| self.plan_news(lead, number, To::Person);
        let mut all = match self.last_with_plans(lead, record) {
            Ok(last) => last.map_or_default(news),
            Err(error) => vec![unknown_plans(&error)],
        };
        let talk = record.talk.as_ref().filter(|_| !record.is_removed);
        all.extend(talk.map_or_default(|talk| news(talk.number)));
        all
    }

    /// What there is to say of the plans of `lead` in this `conversation` that no later one replaces,
    /// each a sentence. A plan that is added is there with its tasks. If nobody can tell, a sentence says
    /// that, because a lead goes on without them.
    pub(super) fn plan_news(&self, lead: &LeadKey, conversation: u32, to: To) -> Vec<String> {
        let read = || {
            let drafts = plan::read(&self.0.nook.lead_plans(lead, conversation))?;
            // Nobody can add a plan for a project that is not one of the lead anymore.
            let owner = lead.owner(&Registry::load(&self.0.nook)?)?;
            Ok::<_, Error>((drafts, owner))
        };
        let (drafts, owner) = match read() {
            Ok(read) => read,
            Err(error) => return vec![unknown_plans(&error)],
        };
        let mut news = Vec::new();
        for (number, draft) in plan::all(&drafts) {
            let is_of_lead = owner.projects.iter().any(|it| it.name == draft.project);
            if !is_of_lead || plan::replaced_by(&drafts, number).is_some() {
                continue;
            }
            match self.plan_of(lead, conversation, &drafts, number) {
                Ok(plan) => news.extend(plan_in_words(lead, &plan, &draft.size(), to)),
                Err(error) => news.push(unknown_plans(&error)),
            }
        }
        news
    }

    /// The plan with this `number` of the `drafts` in this `conversation`, as it stands now.
    fn plan_of(
        &self,
        lead: &LeadKey,
        conversation: u32,
        drafts: &[Draft],
        number: u32,
    ) -> Result<LeadPlan, Error> {
        let draft = plan::numbered(drafts, number);
        let draft = draft.ok_or_else(|| no_plan(conversation, Some(number)))?;
        let registry = Registry::load(&self.0.nook)?;
        let label = registry.label(&registry.find_by_name(&draft.project)?);
        let tasks = self.open_store(&draft.project)?.tasks()?;
        let made = plan::made_by(&tasks, &by_lead(lead, String::new(), conversation, draft));
        Ok(LeadPlan {
            conversation,
            number,
            project: draft.project.clone(),
            label,
            toml: draft.toml.clone(),
            state: plan::state(drafts, number, made),
            // With its conversation, it never shows another plan once that is over.
            command: format!(
                "{} plan {number} --conversation {conversation}",
                lead.command()
            ),
            limits: Vec::new(),
        })
    }

    /// Creates the tasks of `draft`, or only checks them. Every mistake is in the one error.
    fn request_plan(
        &self,
        lead: &LeadKey,
        conversation: u32,
        draft: &Draft,
        read: &[Issue],
        only_check: bool,
    ) -> Result<Response, Error> {
        let mut file = TaskFile::parse(&draft.toml);
        for task in &mut file.tasks {
            let issue = read.iter().find(|it| Some(it.number) == task.issue);
            task.read = issue.cloned();
        }
        let mut found = bad_prompts(&file);
        if !only_check {
            found.extend(unread_issues(&file));
        }
        let only_check = only_check || !file.is_valid() || !found.is_empty();
        let owner = lead.owner(&Registry::load(&self.0.nook)?)?;
        let by_lead = by_lead(lead, owner.label, conversation, draft);
        let mut answer = Err(Error::other("the plan has no [[task]]"));
        if !file.tasks.is_empty() {
            let (project, by_lead) = (&draft.project, Some(&by_lead));
            match self.request_all_now(project, &file.tasks, only_check, None, by_lead, false)? {
                Response::TasksRefused { mistakes } => found.extend(mistakes),
                other => answer = Ok(other),
            }
        }
        let mistakes: Vec<_> = file
            .mistakes(found)
            .into_iter()
            .map(|it| format!("line {}: {}", it.line, it.message))
            .collect();
        if mistakes.is_empty() {
            return answer;
        }
        let mistakes = mistakes.join("; ");
        Err(Error::other(format!("the plan is not right, {mistakes}")))
    }
}

fn unknown_plans(error: &Error) -> String {
    let error = describe(error);
    format!("Nook cannot tell now which plans of the lead wait for an answer: {error}.")
}

/// The sentence about a `plan` of `lead` of this `size`, if there is something to say.
fn plan_in_words(lead: &LeadKey, plan: &LeadPlan, size: &str, to: To) -> Option<String> {
    let (command, label) = (&plan.command, one_line(&plan.label));
    let what = format!("plan {}, with {size} for {label}", plan.number);
    // The status names the leads of all projects, and elsewhere the command is about another one.
    let place = match lead {
        LeadKey::Project(_) => "in the directory of the project, ",
        LeadKey::Group(_) => "",
    };
    match (&plan.state, to) {
        (PlanState::Open, To::Person) => Some(format!(
            "The lead has drafted {what}: {place}`{command}` shows it and asks you."
        )),
        (PlanState::Open, To::Lead) => Some(format!(
            "The person has not agreed to {what} yet. They see it with `{command}`."
        )),
        (PlanState::TurnedDown, To::Lead) => Some(format!("The person has turned down {what}.")),
        _ => None,
    }
}

/// What is recorded with each task of `draft`.
fn by_lead(lead: &LeadKey, label: String, conversation: u32, draft: &Draft) -> ByLead {
    ByLead {
        lead: lead.clone(),
        label,
        conversation,
        call: draft.call.clone(),
        by_itself: false,
        reason: None,
        reasons: [].into(),
    }
}

/// The prompts of `file` that a lead may not write, as for a single task.
fn bad_prompts(file: &TaskFile) -> Vec<Mistake> {
    let mut bad = Vec::new();
    for (task, it) in file.tasks.iter().enumerate() {
        if let Some(Err(error)) = it.prompt.as_deref().map(check_prompt) {
            bad.push(Mistake {
                task,
                field: Field::Prompt,
                message: error.to_string(),
            });
        }
    }
    bad
}

/// The issues that the tasks of `file` name and the person has not read. The agent would get a text that
/// they never saw.
fn unread_issues(file: &TaskFile) -> Vec<Mistake> {
    let mut unread = Vec::new();
    for (task, it) in file.tasks.iter().enumerate() {
        if let (Some(number), None) = (it.issue, &it.read) {
            unread.push(Mistake {
                task,
                field: Field::Issue,
                message: format!(
                    "you were not shown the text of issue #{number}, which its agent gets"
                ),
            });
        }
    }
    unread
}

fn no_plan(conversation: u32, number: Option<u32>) -> Error {
    Error::other(match number {
        Some(number) => format!("there is no plan {number} in conversation {conversation}"),
        None => format!(
            "the lead has drafted no plan in conversation {conversation}; tell it what you want done \
             in several tasks, and it does"
        ),
    })
}

#[cfg(test)]
mod tests;
