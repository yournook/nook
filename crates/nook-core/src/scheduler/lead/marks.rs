//! How the leads stand, for the clients that follow the projects.
//!
//! What a program does is known here at once, and what is recorded is read when something says that it
//! changed. Only whether an agent can be the lead costs Git, so that is looked up beside everything
//! else, and what was known before counts until then.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, sleep_until};

use super::Scheduler;
use crate::Error;
use crate::activity::INTERVAL;
use crate::config::{Agent, load_home, load_project};
use crate::error::describe;
use crate::lead::decide::{at_rest, choose, choose_for_group};
use crate::lead::key::LeadKey;
use crate::lead::protocol::{LeadMark, LeadState};
use crate::lead::record::Record;
use crate::project::protocol::ProjectList;
use crate::project::{ProjectName, Registry};

/// How long to wait before the settings are read again, which can change without a word to Nook.
const LOOK_AGAIN: Duration = Duration::from_mins(2);

/// How long the repository of one project may take to say which agents it has.
const ANSWER_LIMIT: Duration = Duration::from_secs(5);

/// What a client knows of the leads by now.
#[derive(Debug)]
pub(in crate::scheduler) struct Marks {
    scheduler: Scheduler,
    changed: watch::Receiver<()>,
    /// The leads that an agent can be.
    there: BTreeSet<LeadKey>,
    /// How each of them stands while no program of it runs.
    at_rest: BTreeMap<LeadKey, LeadState>,
    /// Finds out which are there.
    look: Option<JoinHandle<BTreeSet<LeadKey>>>,
    next_look: Instant,
}

impl Marks {
    pub(in crate::scheduler) fn new(scheduler: Scheduler) -> Self {
        Self {
            changed: scheduler.0.leads.follow(),
            scheduler,
            there: BTreeSet::new(),
            at_rest: BTreeMap::new(),
            look: None,
            next_look: Instant::now(),
        }
    }

    /// Takes in that the projects are others now, or their groups.
    pub(in crate::scheduler) async fn projects_changed(&mut self) {
        self.look();
        self.read_records().await;
    }

    /// Returns once a lead can stand in another way. To drop this loses nothing if
    /// [`projects_changed`](Self::projects_changed) comes next.
    pub(in crate::scheduler) async fn changed(&mut self) {
        let runs = !self.scheduler.0.leads.programs().is_empty();
        let looks = self.look.is_some();
        let found = async {
            match &mut self.look {
                Some(look) => look.await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            found = found => {
                (self.look, self.next_look) = (None, Instant::now() + LOOK_AGAIN);
                // Its panic is in the log, and what was known before still counts.
                if let Ok(there) = found {
                    self.there = there;
                }
                self.read_records().await;
            }
            // It fails only if the sender is gone, which `self` has.
            _ = self.changed.changed() => self.read_records().await,
            // What a program does then is asked by `of`.
            () = sleep(INTERVAL), if runs => {}
            () = sleep_until(self.next_look), if !looks => self.look(),
        }
    }

    /// The marks of the projects and the groups in `list`, in its order.
    pub(in crate::scheduler) fn of(&self, list: &ProjectList) -> Vec<LeadMark> {
        let programs = self.scheduler.0.leads.programs();
        let projects = list.projects.iter();
        let projects = projects.map(|it| LeadKey::Project(it.project.name.clone()));
        let groups = list.groups.iter().map(|it| LeadKey::Group(it.id.clone()));
        let marks = projects.chain(groups).filter_map(|of| {
            let state = match programs.get(&of) {
                Some(program) => program.shown(),
                None => *self.at_rest.get(&of)?,
            };
            Some(LeadMark { of, state })
        });
        marks.collect()
    }

    /// Begins to find out which leads are there. An earlier look does not count anymore.
    fn look(&mut self) {
        let (scheduler, before) = (self.scheduler.clone(), self.there.clone());
        self.look = Some(tokio::spawn(async move {
            let looks = scheduler.blocking(move |this| this.leads_there(before));
            looks.await
        }));
    }

    async fn read_records(&mut self) {
        let there = self.there.clone();
        let reads = self.scheduler.blocking(move |this| {
            let state = |lead: LeadKey| {
                // Without its record, nobody can tell, and whoever talks with it hears why.
                let mut record = Record::read(&this.0.nook.lead_record(&lead)).ok()?;
                // A start that failed can still be there, such as after the disk was full.
                record.take_back();
                let talk = record.talk.filter(|_| !record.is_removed);
                Some((lead, at_rest(talk.is_some_and(|talk| talk.is_answered))))
            };
            there.into_iter().filter_map(state).collect()
        });
        self.at_rest = reads.await;
    }
}

impl Scheduler {
    /// The leads that an agent can be, if it was these `before`. What cannot be found out now stays as
    /// it was.
    fn leads_there(&self, before: BTreeSet<LeadKey>) -> BTreeSet<LeadKey> {
        let nook = &self.0.nook;
        let registry = match Registry::load(nook) {
            Ok(registry) => registry,
            Err(error) => {
                let error = describe(&error);
                tracing::debug!(error, "could not look for the leads");
                return before;
            }
        };
        let mut agents: HashMap<ProjectName, Vec<Agent>> = HashMap::new();
        for project in registry.projects() {
            match self.agents_of(&project.name) {
                Ok(found) => {
                    agents.insert(project.name, found);
                }
                Err(error) => {
                    let (project, error) = (project.name, describe(&error));
                    tracing::debug!(%project, error, "could not find out if it has a lead");
                }
            }
        }
        // Those of no project can be read either if this fails.
        let home = load_home(nook).map_or_default(|home| home.agents);
        let mut there = BTreeSet::new();
        for project in registry.projects() {
            let can = agents.get(&project.name).map(|it| choose(it).is_ok());
            let lead = LeadKey::Project(project.name);
            if can.unwrap_or_else(|| before.contains(&lead)) {
                there.insert(lead);
            }
        }
        for group in registry.groups() {
            let known = group.projects.iter();
            let known: Vec<_> = known.filter_map(|it| agents.get_key_value(it)).collect();
            let knows_all = known.len() == group.projects.len();
            let of_projects = known.into_iter().map(|(name, agents)| (name, &**agents));
            let can = choose_for_group(&home, of_projects).is_ok();
            let lead = LeadKey::Group(group.id);
            if can || (!knows_all && before.contains(&lead)) {
                there.insert(lead);
            }
        }
        there
    }

    /// The agents of `project`. Its repository can be on a disk that does not answer, and the marks
    /// of the other projects wait for it only once.
    fn agents_of(&self, project: &ProjectName) -> Result<Vec<Agent>, Error> {
        if self.0.leads.hangs(project) {
            return Err(Error::other("its repository still does not answer"));
        }
        let (tell, told) = mpsc::channel();
        let (nook, name) = (self.0.nook.clone(), project.clone());
        let reads = move || {
            let read = load_project(&nook, &name);
            let _ = tell.send(read.map(|(_, loaded)| loaded.config.agents));
        };
        let reader = { thread::Builder::new().spawn(reads) }
            .map_err(|error| Error::failed("could not start a thread".to_owned(), error))?;
        told.recv_timeout(ANSWER_LIMIT).unwrap_or_else(|_| {
            tracing::warn!(%project, "its repository does not answer, so nook cannot tell if it has a lead");
            self.0.leads.note_hang(project.clone(), reader);
            Err(Error::other("its repository does not answer"))
        })
    }
}

#[cfg(test)]
mod tests;
