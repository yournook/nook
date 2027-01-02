//! Which agent a lead is, where it runs, and what it is told.

use std::path::{Path, PathBuf};

use nook_agent::{LeadContext, LeadStart};
use nook_protocol::lead::LeadOf;
use nook_protocol::text::shell_word;

use crate::Error;
use crate::records::config::{self, Settings, home_settings, load_project, merge};
use crate::records::task::conversations::Conversation;
use crate::records::task_log;
use crate::repository::project::group::{GroupId, GroupKey};
use crate::repository::project::{Project, ProjectName, Registry};
use crate::run::lead::group::{self, Member};
use crate::run::lead::{ASKS_BEFORE, Record, about_project};
use crate::run::operation::{self, Hooks};
use crate::run::worktree::main_worktree;
use crate::service::scheduler::Scheduler;
use crate::system::environment::Environment;
use crate::system::error::describe;

pub(super) struct Plan {
    pub(super) dir: PathBuf,
    /// The clones, if it works in more than `dir`.
    also: Vec<String>,
    /// What it is told in its arguments, if its kind has a way for that.
    about: Option<String>,
    /// What it is told in a file in `dir`.
    pub(super) file: Option<String>,
    pub(super) projects: Vec<ProjectName>,
    pub(super) agent: config::Agent,
    pub(super) environment: Environment,
    pub(super) conversation: Option<Conversation>,
    /// The arguments of `nook` that clear the conversation.
    pub(super) clears: String,
}

impl Plan {
    /// `logs` is the directory of the lead.
    pub(super) fn start(&self, logs: &Path, hooks: &Hooks) -> Result<LeadStart, Error> {
        let args = self.agent.interactive_args()?;
        let Some(kind) = self.agent.kind else {
            return Ok(LeadStart::unchanged(args));
        };
        let new = operation::new_uuid()
            .map_err(|error| Error::failed("could not make an ID for the conversation", error))?;
        let start = kind.lead(&LeadContext {
            args,
            dir: &self.dir,
            files: &task_log::agent_files(logs),
            nook: hooks.program()?,
            conversation: match &self.conversation {
                Some(conversation) => nook_agent::Conversation::Resumed(&conversation.session),
                None => nook_agent::Conversation::New(&new),
            },
            also: &self.also,
            about: self.about.as_deref(),
            asks_before: &ASKS_BEFORE.map(str::to_owned),
        });
        start.map_err(Error::other)
    }
}

impl Scheduler {
    pub(super) fn plan_lead(&self, of: &LeadOf) -> Result<Plan, Error> {
        match of {
            LeadOf::Project(name) => self.plan_for_project(of, name),
            LeadOf::Group(id) => self.plan_for_group(of, id),
        }
    }

    fn plan_for_project(&self, of: &LeadOf, name: &ProjectName) -> Result<Plan, Error> {
        let nook = &self.0.nook;
        let (project, loaded) = load_project(nook, name)?;
        if let Some(stop) = self.open_store(name)?.stop()? {
            return Err(Error::ProjectStopped { stop });
        }
        let agent = first_that_talks(&loaded.config.agents, "nook.toml or ~/.nook/nook.toml")?;
        Ok(Plan {
            dir: main_worktree(&nook.project_lock(name), &project.git_dir)?,
            also: Vec::new(),
            about: Some(about_project()),
            file: None,
            projects: Vec::new(),
            conversation: self.conversation_of(of, &agent)?,
            agent,
            environment: self.0.environment.with_overrides(&loaded.config.env),
            clears: "lead clear".to_owned(),
        })
    }

    /// The settings are those of the person, because those of one project say nothing about the
    /// others.
    fn plan_for_group(&self, of: &LeadOf, id: &GroupId) -> Result<Plan, Error> {
        let nook = &self.0.nook;
        let config = merge(home_settings(nook)?, Settings::default());
        let agent = first_that_talks(&config.agents, "~/.nook/nook.toml")?;
        let registry = Registry::load(nook)?;
        let group = registry.find_group(&GroupKey::Id(id.clone()))?;
        let mut members = Vec::new();
        for name in &group.projects {
            let project = registry.find_by_name(name)?;
            members.push(Member {
                label: registry.label(&project),
                clone: self.clone_of(&project),
            });
        }
        let also: Vec<_> = { members.iter() }
            .filter_map(|member| member.clone.clone().ok())
            .collect();
        if also.is_empty() {
            let why = members.iter().filter_map(|member| {
                let why = member.clone.as_ref().err()?;
                Some(format!("{}: {why}", member.label))
            });
            let why: Vec<_> = why.collect();
            return Err(Error::other(format!(
                "it can work in no project of the group; {}",
                why.join("; ")
            )));
        }
        Ok(Plan {
            dir: nook.group_dir(id),
            also,
            about: None,
            file: Some(group::about(&group.name, &members)),
            projects: group.projects,
            conversation: self.conversation_of(of, &agent)?,
            agent,
            environment: self.0.environment.with_overrides(&config.env),
            clears: format!("lead clear --group={}", shell_word(group.name.as_str())),
        })
    }

    /// Or why no lead works there.
    fn clone_of(&self, project: &Project) -> Result<String, String> {
        let stop = self.open_store(&project.name);
        let stop = stop
            .and_then(|store| store.stop())
            .map_err(|error| describe(&error))?;
        if let Some(stop) = stop {
            return Err(stop.to_string());
        }
        let dir = main_worktree(&self.0.nook.project_lock(&project.name), &project.git_dir);
        let dir = dir.map_err(|error| describe(&error))?;
        if !dir.is_dir() {
            return Err(format!("its clone {} is not there", dir.display()));
        }
        let dir = dir.into_os_string().into_string();
        dir.map_err(|dir| format!("the path of its clone {} is not UTF-8", dir.display()))
    }

    /// The last one, if the next start can go on in it.
    fn conversation_of(
        &self,
        of: &LeadOf,
        agent: &config::Agent,
    ) -> Result<Option<Conversation>, Error> {
        let last = Record::read(&self.0.nook.lead_record(of))?;
        let last = last.and_then(|record| record.conversation());
        let own = last.filter(|it| it.agent == agent.name && it.kind == agent.kind);
        Ok(own.filter(|it| {
            let resume = agent.kind.and_then(|kind| kind.resume());
            let args = agent.interactive_args.as_deref().unwrap_or_default();
            resume.is_some_and(|resume| (resume.check)(args, None, &it.session).is_ok())
        }))
    }
}

/// `files` is where the `agents` are from.
fn first_that_talks(agents: &[config::Agent], files: &str) -> Result<config::Agent, Error> {
    let can = |agent: &&config::Agent| agent.check_interactive(false).is_ok();
    match (agents.iter().find(can), agents.first()) {
        (Some(agent), _) => Ok(agent.clone()),
        (None, Some(first)) => Err(first.check_interactive(false).unwrap_err()),
        (None, None) => Err(Error::other(format!("there is no [[agent]] in {files}"))),
    }
}
