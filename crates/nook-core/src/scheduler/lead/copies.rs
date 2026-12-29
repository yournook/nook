//! All the copies of a lead together, each of which is looked after by [`PrivateCopy`] alone.
//!
//! The lead of a project has one, and does not go on without it. The lead of a group goes on with those
//! that it can read, and is told why it cannot read the others.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

use tokio::runtime::Handle;
use tokio::task::spawn_blocking;
use tokio::time::{Instant, timeout_at};

use super::Scheduler;
use crate::Error;
use crate::branch::resolve_branch;
use crate::config::{LoadedConfig, load_project};
use crate::error::describe;
use crate::lead::copy::beside::take_beside;
use crate::lead::copy::{Change, NO_ANSWER, PrivateCopy, Settled, changes};
use crate::lead::decide::{have_left, left};
use crate::lead::key::{LeadKey, Owner};
use crate::lead::record::{Copied, Known, Record, names_in};
use crate::paths::NookDir;
use crate::project::{Project, ProjectName, Registry};
use crate::task_git::file_error;
use crate::worktree::is_gone;

/// The commit that a new task of a project would start with now, which its copy gets.
pub(super) struct Latest {
    pub(super) project: Project,
    pub(super) loaded: LoadedConfig,
    pub(super) commit: String,
}

impl Latest {
    fn find(nook: &NookDir, name: &ProjectName) -> Result<Self, Error> {
        let (project, loaded) = load_project(nook, name)?;
        let commit = resolve_branch(&project.git_dir, loaded.base_branch())?;
        Ok(Self {
            project,
            loaded,
            commit,
        })
    }
}

/// Why nobody can tell the last commit of a project now.
#[derive(Debug)]
pub(super) struct Unknown {
    pub(super) error: Error,
    /// Whether its repository did not answer. Nobody may ask it again then, because that has no limit.
    is_stalled: bool,
}

impl From<Error> for Unknown {
    fn from(error: Error) -> Self {
        Self {
            error,
            is_stalled: false,
        }
    }
}

/// What was found out about each project.
pub(super) type LatestOf = BTreeMap<ProjectName, Result<Latest, Unknown>>;

/// What a look at all copies has come to.
pub(super) struct Looked {
    /// What happened to them, each a sentence.
    pub(super) said: Vec<String>,
    /// Why a program that works in a copy cannot go on there, see [`Settled::replaced`].
    pub(super) replaced: Option<&'static str>,
}

impl Looked {
    /// What happened to the copies while a program works in them.
    ///
    /// # Errors
    ///
    /// Fails if it cannot go on there.
    pub(super) fn while_it_runs(self) -> Result<Vec<String>, Error> {
        self.replaced
            .map_or(Ok(self.said), |why| Err(Error::other(why)))
    }
}

impl Scheduler {
    /// The copy of `project` that `lead` reads. Git gets the environment of the daemon, and not the
    /// `[env]` of a project.
    pub(super) fn private_copy<'a>(
        &'a self,
        lead: &'a LeadKey,
        project: &'a ProjectName,
    ) -> PrivateCopy<'a> {
        PrivateCopy {
            nook: &self.0.nook,
            lead,
            project,
            environment: &self.0.environment,
        }
    }

    /// The projects of which `lead` has a copy, or something that Nook has made for one. The record can
    /// be gone while that is there.
    fn copies_of(&self, lead: &LeadKey, record: &Record) -> Result<BTreeSet<ProjectName>, Error> {
        let gits = self.0.nook.lead_gits(lead);
        let made = names_in(&gits).map_err(|error| file_error(&gits, &error))?;
        let mut copies: BTreeSet<_> = record.copies.keys().cloned().chain(made).collect();
        if let LeadKey::Project(project) = lead {
            copies.insert(project.clone());
        }
        Ok(copies)
    }

    /// Asks all repositories of the `projects` at once for their last commits, and waits `until` then.
    pub(super) fn look_up<'a>(
        &self,
        projects: impl Iterator<Item = &'a ProjectName>,
        until: Instant,
    ) -> LatestOf {
        let looks = projects.map(|name| {
            let (nook, of) = (self.0.nook.clone(), name.clone());
            let look = spawn_blocking(move || Latest::find(&nook, &of));
            (name.clone(), look)
        });
        let looks: Vec<_> = looks.collect();
        let found = looks.into_iter().map(|(name, look)| {
            let found = Handle::current().block_on(timeout_at(until, look));
            let found = match found {
                Ok(looked) => looked
                    .unwrap_or_else(|error| Err(Error::other(error.to_string())))
                    .map_err(Unknown::from),
                Err(_) => Err(Unknown {
                    error: Error::other(NO_ANSWER),
                    is_stalled: true,
                }),
            };
            (name, found)
        });
        found.collect()
    }

    /// Looks at the copy of each project that the conversation `number` of `lead` `knows`, as `look`
    /// does that, and at what is beside them. The `record` keeps what happened to them for the person.
    ///
    /// # Errors
    ///
    /// Fails if the lead must not go on. That of a group does without a copy that cannot be used.
    pub(super) fn settle_each(
        &self,
        lead: &LeadKey,
        record: &mut Record,
        number: u32,
        knows: &[Known],
        mut look: impl FnMut(&mut Record, &ProjectName) -> Result<Settled, Error>,
    ) -> Result<Looked, Error> {
        let mut said = Vec::new();
        let copies = self.0.nook.lead_copies(lead);
        // The lead of a group works above its copies, and finds another copy there. That of a project
        // works in the copy itself.
        let mut replaced = (lead.is_group() && is_gone(&copies) == Ok(true))
            .then_some("somebody deleted the directory in which it worked");
        for Known { name, label, .. } in knows {
            // From here on, it is no longer taken for something beside the copies.
            record.copy_mut(name);
            match look(record, name) {
                Ok(settled) => {
                    if settled.commit.is_some() {
                        record.copy_mut(name).missing = None;
                    }
                    let of_it = settled.said.into_iter().map(|sentence| {
                        if lead.is_group() {
                            format!("{label}: {sentence}")
                        } else {
                            sentence
                        }
                    });
                    said.extend(of_it);
                    if !lead.is_group() {
                        replaced = settled.replaced;
                    }
                }
                Err(error) if lead.is_group() => {
                    record.copy_mut(name).missing = Some(describe(&error));
                }
                Err(error) => return Err(error),
            }
        }
        for sentence in &said {
            record.say(sentence);
        }
        record.write(&self.0.nook.lead_record(lead))?;
        take_beside(&self.0.nook, lead, record, number)?;
        Ok(Looked { said, replaced })
    }

    /// Brings the copy of the project `name` to its `latest` commit, or leaves it at the one that it
    /// has if nobody can tell that. The `projects` are for [`look_at`](Self::look_at).
    pub(super) fn update_copy(
        &self,
        lead: &LeadKey,
        record: &mut Record,
        number: u32,
        name: &ProjectName,
        latest: &Result<Latest, Unknown>,
        projects: &[Project],
    ) -> Result<Settled, Error> {
        let latest = match latest {
            Ok(latest) => latest,
            Err(Unknown { error, is_stalled }) => {
                let settled = if *is_stalled {
                    // What the lead has changed there waits for a later look.
                    as_recorded(record, name)
                } else {
                    self.look_at(lead, record, number, name, projects)?
                };
                let error = describe(error);
                let copied = record.copy_mut(name);
                copied.behind = Some(format!(
                    "The copy that the lead reads was not brought up to date, because Nook could not \
                     find out what the last commit is: {error}."
                ));
                if lead.is_group() && settled.commit.is_none() {
                    (copied.missing, copied.behind) = (Some(error), None);
                }
                return Ok(settled);
            }
        };
        let own = &latest.loaded.config.forbid.own;
        own.clone_into(&mut record.copy_mut(name).forbid);
        let branch = latest.loaded.base_branch();
        if record.copy_mut(name).commit().is_none() {
            branch.clone_into(&mut record.copy_mut(name).branch);
        }
        let (repo, to) = (&latest.project.git_dir, Some(&*latest.commit));
        let copy = self.private_copy(lead, name);
        let settled = copy.settle(record, number, repo, to)?;
        let copied = record.copy_mut(name);
        copied.behind.clone_from(&settled.behind);
        if settled.commit.as_deref() == to {
            branch.clone_into(&mut copied.branch);
        }
        Ok(settled)
    }

    /// Takes what the lead has changed out of the copy of the project `name`, which stays at its commit.
    /// Its repository is where one of the `projects` has it, or where it is registered.
    pub(super) fn look_at(
        &self,
        lead: &LeadKey,
        record: &mut Record,
        number: u32,
        name: &ProjectName,
        projects: &[Project],
    ) -> Result<Settled, Error> {
        let copy = self.private_copy(lead, name);
        let known = projects.iter().find(|it| it.name == *name).cloned();
        let registered = || {
            let registry = Registry::load(&self.0.nook);
            registry.and_then(|it| it.find_by_name(name)).ok()
        };
        if let Some(project) = known.or_else(registered) {
            return copy.settle(record, number, &project.git_dir, None);
        }
        // Nobody can make it again then, but what changed is kept.
        let caught = copy.take_out(record, number)?;
        Ok(Settled {
            caught,
            ..as_recorded(record, name)
        })
    }

    /// Takes what the lead has changed out of all copies, and what is beside them, once no program of
    /// it runs. Returns that.
    ///
    /// # Errors
    ///
    /// Fails if a change could not be kept. The others are kept by then, and the next call goes on.
    pub(super) fn take_out_all(
        &self,
        lead: &LeadKey,
        record: &mut Record,
        conversation: u32,
    ) -> Result<Vec<Change>, Error> {
        let mut all = Vec::new();
        let mut failed = None;
        for name in self.copies_of(lead, record)? {
            match self
                .private_copy(lead, &name)
                .take_out(record, conversation)
            {
                Ok(caught) => all.extend(caught),
                Err(error) => failed = failed.or(Some(error)),
            }
        }
        if let Some(error) = failed {
            return Err(error);
        }
        all.extend(take_beside(&self.0.nook, lead, record, conversation)?);
        Ok(all)
    }

    /// Why the conversation in `record` is over, if it is: it knows a project that has left the group
    /// since, or the group was dissolved. Only a removal ends the one with the lead of a project.
    ///
    /// # Errors
    ///
    /// Fails if nobody can tell.
    pub(super) fn why_over(
        &self,
        lead: &LeadKey,
        record: &Record,
    ) -> Result<Option<String>, Error> {
        let registry = Registry::load(&self.0.nook)?;
        let Some(talk) = record.talk.as_ref().filter(|_| lead.is_group()) else {
            return Ok(None);
        };
        Ok(match lead.owner(&registry) {
            Ok(owner) => {
                let gone = self.0.leads.seat(lead).gone();
                have_left(&left(&talk.projects, &owner.projects, &gone))
            }
            Err(_) => Some("its group was dissolved".to_owned()),
        })
    }

    /// Gives up what belongs to projects that `owner` does not have anymore: first the conversation
    /// that knows them, and then their copies. What the lead has changed is kept. No program of it may
    /// run.
    ///
    /// # Errors
    ///
    /// Fails if a change could not be kept, or if a copy is still there that the lead must not read. The
    /// next call goes on with it.
    pub(super) fn let_go(
        &self,
        lead: &LeadKey,
        record: &mut Record,
        owner: &Owner,
    ) -> Result<(), Error> {
        let file = self.0.nook.lead_record(lead);
        let seat = self.0.leads.seat(lead);
        let gone = seat.gone();
        // What a start knew that failed is no reason to give up the conversation before it.
        self.take_back(lead, record)?;
        let knows = record.talk.as_ref().map_or(&[][..], |talk| &talk.projects);
        if let Some(why) = have_left(&left(knows, &owner.projects, &gone)) {
            let number = record.conversation();
            self.take_out_all(lead, record, number)?;
            record.say(format!(
                "The lead begins a new conversation, because {why}."
            ));
            let has_none = changes(&self.0.nook, lead, number).is_ok_and(|it| it.is_empty());
            if !has_none {
                record.say(kept_in(&self.0.nook, lead, number));
            }
            record.end_talk(SystemTime::now());
            record.write(&file)?;
        }
        seat.forget_gone(&gone);
        let mut copies = self.copies_of(lead, record)?;
        copies.retain(|name| !owner.has(name));
        let removed = self.remove_copies(lead, record, copies.iter().cloned());
        let is_there = |name| is_gone(&self.0.nook.lead_copy(lead, name)) != Ok(true);
        match removed {
            // Nothing is left that the lead could read, so this keeps it from no other project. The next
            // look finds what is still there of Nook's own.
            Err(error) if !copies.iter().any(is_there) => {
                let error = describe(&error);
                tracing::error!(%lead, error, "could not delete all that a copy of a lead needed");
                record.copies.retain(|name, _| owner.has(name));
                record.write(&file)
            }
            removed => removed,
        }
    }

    /// Whether [`let_go`](Self::let_go) has something to do. What cannot be looked at can be that.
    pub(super) fn has_more_than(&self, lead: &LeadKey, record: &Record, owner: &Owner) -> bool {
        let knows = record.talk.as_ref().map_or(&[][..], |talk| &talk.projects);
        let gone = self.0.leads.seat(lead).gone();
        let copies = self.copies_of(lead, record);
        !left(knows, &owner.projects, &gone).is_empty()
            || copies.map_or(true, |copies| copies.iter().any(|name| !owner.has(name)))
    }

    /// Deletes the copies of these projects. One that cannot be deleted keeps no other one.
    fn remove_copies(
        &self,
        lead: &LeadKey,
        record: &mut Record,
        projects: impl Iterator<Item = ProjectName>,
    ) -> Result<(), Error> {
        let conversation = record.conversation();
        let mut failed = None;
        for name in projects {
            let copy = self.private_copy(lead, &name);
            let removed = copy.remove(record, conversation).and_then(|_| {
                record.copies.remove(&name);
                record.write(&self.0.nook.lead_record(lead))
            });
            failed = failed.or(removed.err());
        }
        failed.map_or(Ok(()), Err)
    }

    /// Deletes all copies of a lead whose project or group is gone, and keeps what it has changed.
    pub(super) fn remove_all_copies(
        &self,
        lead: &LeadKey,
        record: &mut Record,
    ) -> Result<(), Error> {
        let nook = &self.0.nook;
        let copies = self.copies_of(lead, record)?.into_iter();
        self.remove_copies(lead, record, copies)?;
        take_beside(nook, lead, record, record.conversation())?;
        let dirs: [PathBuf; 3] = [
            nook.lead_copies(lead),
            nook.lead_gits(lead),
            nook.lead_scratches(lead),
        ];
        for dir in dirs {
            // One in which something is left stays.
            let _ = fs::remove_dir(dir);
        }
        Ok(())
    }
}

/// The copy of the project `name` as the `record` has it.
fn as_recorded(record: &Record, name: &ProjectName) -> Settled {
    let commit = record.copies.get(name).and_then(Copied::commit);
    Settled {
        commit: commit.map(str::to_owned),
        ..Settled::default()
    }
}

/// Says where the changes of a conversation are that is over.
pub(super) fn kept_in(nook: &NookDir, lead: &LeadKey, conversation: u32) -> String {
    format!(
        "What the lead changed in the conversation {conversation} is kept in {}.",
        nook.lead_changes(lead, conversation).display()
    )
}
