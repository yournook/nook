//! `lead.json`, what the next daemon has to know of a lead.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, ErrorKind};
use std::mem::replace;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use nook_agent::Kind;
use nook_shell::Rule;
use serde::{Deserialize, Serialize};

use super::did::Did;
use super::key::LeadKey;
use crate::error::describe;
use crate::event::{AccountUsed, ProcessGroupStarted, to_millis};
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::recovery::event::Leader;
use crate::resume::Conversation;
use crate::task_git::file_error;
use crate::worktree::is_gone;
use crate::{Error, private};

/// What `lead.json` has. It is written before each step that a daemon could die in, so what is in
/// memory never says more than the file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Record {
    /// What is known of the copy of each project.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) copies: BTreeMap<ProjectName, Copied>,
    /// The names in the directory of the copies that Nook gave to what it could only rename there.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(super) aside: BTreeSet<String>,
    /// The number of the last conversation, or 0 if there was none.
    #[serde(default)]
    pub(crate) last: u32,
    /// The conversations before the one with this number were about an earlier project of the same name.
    #[serde(default)]
    pub(crate) first: u32,
    /// The conversation that the next talk goes on in, if there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) talk: Option<Talk>,
    /// When each conversation that is over has ended, in milliseconds since 1970. One that ended before
    /// Nook recorded this is not there.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) ended: BTreeMap<u32, i64>,
    /// What a person has to know and was not told yet, each a sentence.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) said: Vec<String>,
    /// What the lead did without being asked, the first first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) did: Vec<Did>,
    /// Until when a person has seen what the lead did, in milliseconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) did_seen_ms: Option<i64>,
    /// Whether a program got a message without ever saying anything through its hook. It holds until a
    /// later one says something, and is not news as `said` is.
    #[serde(default)]
    pub(crate) is_silent: bool,
    /// Whether the project was removed. Then nobody goes on in the conversation, also not in a later
    /// project of the same name, and the copy goes once the program is over.
    #[serde(default)]
    pub(crate) is_removed: bool,
}

/// The copy of one project, as far as it is recorded.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Copied {
    /// `None` if Nook has made no copy, or has removed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) state: Option<State>,
    /// The branch whose files the copy has, or is to get if it has none.
    #[serde(default)]
    pub(crate) branch: String,
    /// Why the copy does not have the last commit, a sentence. It holds until the next update, and is
    /// not news as [`Record::said`] is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) behind: Option<String>,
    /// Why the lead of a group cannot use it, a sentence. It holds until the next look.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) missing: Option<String>,
    /// What its project forbade when Nook could read its settings last. It holds for a start at which
    /// nobody can.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) forbid: Vec<Rule>,
}

impl Copied {
    /// The commit whose files the lead reads there, if they are those of one.
    pub(crate) fn commit(&self) -> Option<&str> {
        match &self.state {
            Some(State::At { commit, .. }) if self.missing.is_none() => Some(commit),
            _ => None,
        }
    }
}

/// A project that a conversation knows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Known {
    pub(crate) name: ProjectName,
    /// What people called it when the program started last.
    pub(crate) label: String,
    /// Whether it joined the group after the conversation began.
    #[serde(default)]
    pub(crate) has_joined: bool,
}

/// A conversation with the lead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a fact of its own that a later daemon needs"
)]
pub(crate) struct Talk {
    /// Its number, from 1 on.
    pub(crate) number: u32,
    /// The projects that it knows, in the order in which they were added to Nook.
    #[serde(default)]
    pub(crate) projects: Vec<Known>,
    /// The name of the agent.
    pub(crate) agent: String,
    /// The project of a group whose settings have that agent, if they are not those for all projects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) agent_of: Option<ProjectName>,
    pub(crate) kind: Option<Kind>,
    /// The account in which it began, as [`Conversation::account`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) account: Option<AccountUsed>,
    /// The ID that the agent gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) session: Option<String>,
    /// The file in which the agent keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) transcript: Option<PathBuf>,
    /// Whether the agent can have got a message in it. Without one, there is nothing to go on with.
    #[serde(default)]
    pub(crate) has_message: bool,
    /// Whether the agent has answered while nobody was there, and nobody has looked at that yet.
    #[serde(default)]
    pub(crate) is_answered: bool,
    /// Why the agent, which was asked to go on in it, said that it cannot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) lost: Option<String>,
    /// The program, from before it runs until nothing of it is left and the copy was looked at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) process: Option<ProcessGroupStarted>,
    /// Whether [`Record::said`] got what there is to say about the end of that program. It stays
    /// recorded after that until it is stopped, and no daemon says it again.
    #[serde(default)]
    pub(crate) is_over: bool,
    /// Whether the hook of that program may not have told of a message, see
    /// [`Program::doubt`](super::program::Program::doubt).
    #[serde(default)]
    pub(crate) may_miss: bool,
    /// The conversation before it, until a program has run in this one. A start that fails gives up
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) follows: Option<Followed>,
}

/// A conversation that could not go on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Followed {
    pub(crate) talk: Box<Talk>,
    /// What [`Record::said`] got about that.
    pub(crate) said: Vec<String>,
}

impl Talk {
    /// A new one, of which only its `number` is known.
    pub(crate) fn new(number: u32) -> Self {
        Self {
            number,
            projects: Vec::new(),
            agent: String::new(),
            agent_of: None,
            kind: None,
            account: None,
            session: None,
            transcript: None,
            has_message: false,
            is_answered: false,
            lost: None,
            process: None,
            is_over: false,
            may_miss: false,
            follows: None,
        }
    }

    /// Takes in that the program is about to run in the group of `leader`, on the computer that was
    /// started as `boot_id`.
    pub(crate) fn begin(&mut self, leader: Leader, boot_id: String) {
        let process = ProcessGroupStarted::new(leader, boot_id, None);
        (self.process, self.is_over) = (Some(process), false);
    }

    /// The conversation that an agent can go on in, if its ID is known.
    pub(crate) fn conversation(&self) -> Option<Conversation> {
        Some(Conversation {
            agent: self.agent.clone(),
            kind: self.kind,
            session: self.session.clone()?,
            transcript: self.transcript.clone(),
            account: self.account.clone(),
        })
    }
}

/// What the [private copy](super::copy) is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum State {
    /// It has the files of `commit`. What differs is a change of the lead.
    At {
        commit: String,
        /// The paths that are not as in the commit and still no change, because the disk takes
        /// each for another one, as with names that differ only in case.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        same_file: Vec<String>,
    },
    /// Nook puts the files of the commit `to` into it. Those of `from` can still be there.
    Making { to: String, from: Option<String> },
    /// Nook moves everything out of it into the change with this number.
    Moving {
        conversation: u32,
        change: u32,
        found: Found,
        /// The commit that it gets then, if one is known.
        to: Option<String>,
        /// Why something in it cannot be moved by itself, a sentence. The directory of the copy is
        /// moved with all that is left in it then.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stuck: Option<String>,
    },
}

/// What is known of the files that are moved out of the copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Found {
    /// The lead has changed these paths.
    Paths(Vec<String>),
    /// Nobody can tell what the lead has changed, for this reason.
    NotCompared(String),
    /// Nook was putting the files of these commits there. Only something else can be from the lead.
    Unfinished { commits: Vec<String> },
}

impl Record {
    /// Reads the record at `file`. One that is not there is that of a lead with which nobody has
    /// talked.
    ///
    /// # Errors
    ///
    /// Fails if it cannot be read or understood. Then nobody may go on as if there was none.
    pub(crate) fn read(file: &Path) -> Result<Self, Error> {
        let failed = |error: Box<dyn std::error::Error + Send + Sync>| {
            let what = format!(
                "could not read {}, which says what Nook has to know of this lead; repair it, or \
                 move it away to begin anew, and Nook keeps what is in its copies",
                file.display()
            );
            Error::failed(what, error)
        };
        match fs::read(file) {
            Ok(text) => serde_json::from_slice(&text).map_err(|error| failed(error.into())),
            Err(error) => match is_gone(file) {
                Ok(true) => Ok(Self::default()),
                Ok(false) => Err(failed(error.into())),
                Err(why) => Err(failed(why.into())),
            },
        }
    }

    /// The records of all leads, also of those whose project or group is removed. One that cannot be
    /// read is in the log, and keeps nobody from the others. Whoever talks with that lead is told why.
    pub(crate) fn read_all(nook: &NookDir) -> Vec<(LeadKey, Self)> {
        let of_projects = leads_in(&nook.leads_of("project"), LeadKey::Project);
        let of_groups = leads_in(&nook.leads_of("group"), |name| LeadKey::Group(name.into()));
        let records = of_projects.into_iter().chain(of_groups).filter_map(|lead| {
            let record = Self::read(&nook.lead_record(&lead)).inspect_err(|error| {
                let error = describe(error);
                tracing::error!(%lead, error, "could not look after a lead");
            });
            Some((lead, record.ok()?))
        });
        records.collect()
    }

    /// Writes the record to `file`, so that whoever reads it finds all of it or all of the last one.
    pub(crate) fn write(&self, file: &Path) -> Result<(), Error> {
        let text = serde_json::to_vec(self).expect("names and numbers are valid JSON");
        private::create_parent(file)
            .and_then(|()| private::replace(file, &text))
            .map_err(|error| Error::failed(format!("could not write {}", file.display()), error))
    }

    /// Keeps `sentence` for the next talk, once.
    pub(crate) fn say(&mut self, sentence: impl Into<String>) {
        let sentence = sentence.into();
        if !self.said.contains(&sentence) {
            self.said.push(sentence);
        }
    }

    /// Begins the conversation `number`. If there was one before that, `said` says why it cannot go on.
    pub(crate) fn begin_anew(&mut self, number: u32, said: Vec<String>) {
        for sentence in &said {
            self.say(sentence);
        }
        let follows = self.talk.take().map(|talk| Followed {
            talk: Box::new(talk),
            said,
        });
        self.last = number;
        self.talk = Some(Talk {
            follows,
            ..Talk::new(number)
        });
    }

    /// Gives up the conversation, which ends `now`, and the one before it that a new one was to follow.
    pub(crate) fn end_talk(&mut self, now: SystemTime) {
        self.end_earlier(now);
        if let Some(talk) = self.talk.take() {
            self.ended.insert(talk.number, to_millis(now));
        }
    }

    /// Gives up the conversation before the last one, because that one goes on now. Returns whether
    /// there was one to give up.
    pub(crate) fn end_earlier(&mut self, now: SystemTime) -> bool {
        let follows = self.talk.as_mut().and_then(|talk| talk.follows.take());
        if let Some(earlier) = &follows {
            self.ended.insert(earlier.talk.number, to_millis(now));
        }
        follows.is_some()
    }

    /// Goes back to the conversation before the last one, if no program has run in that. Returns the
    /// number of the one that is given up. A process of it that may still run is recorded in the one
    /// before, so that the next start stops it.
    pub(crate) fn take_back(&mut self) -> Option<u32> {
        let failed = self.talk.as_mut()?;
        let Followed { mut talk, said } = failed.follows.take()?;
        talk.process = failed.process.take();
        let number = std::mem::replace(&mut self.last, talk.number);
        self.said.retain(|it| !said.contains(it));
        self.talk = Some(*talk);
        Some(number)
    }

    /// The number of the conversation that gets what is found in the copies.
    pub(crate) fn conversation(&self) -> u32 {
        let last = self.last.max(1);
        self.talk.as_ref().map_or(last, |talk| talk.number)
    }

    /// What is recorded of the copy of `project`, to change it.
    pub(crate) fn copy_mut(&mut self, project: &ProjectName) -> &mut Copied {
        self.copies.entry(project.clone()).or_default()
    }

    pub(super) fn state(&self, project: &ProjectName) -> Option<&State> {
        self.copies.get(project)?.state.as_ref()
    }

    /// The changes in the conversation `of` into which Nook is moving a copy.
    pub(super) fn moving(&self, of: u32) -> impl Iterator<Item = u32> {
        let states = { self.copies.values() }.filter_map(|copy| copy.state.as_ref());
        states.filter_map(move |state| match state {
            State::Moving {
                conversation,
                change,
                ..
            } if *conversation == of => Some(*change),
            _ => None,
        })
    }

    /// Whether the conversation with this `number` was about the project as it is there now, and not
    /// about an earlier one of the same name.
    pub(crate) fn is_of_this_project(&self, number: u32) -> bool {
        !self.is_removed && number >= self.first
    }

    /// Whether nobody has talked with the lead yet, or all of that is over.
    pub(crate) fn is_empty(&self) -> bool {
        self.talk.is_none() && self.copies.is_empty()
    }

    /// Whether something was going on when it was written: a program started or ran, a copy was being
    /// changed, or the project was removed.
    pub(crate) fn is_unfinished(&self) -> bool {
        let is_settled = |copy: &Copied| matches!(copy.state, None | Some(State::At { .. }));
        let is_going_on = |it: &Talk| it.process.is_some() || it.follows.is_some();
        self.talk.as_ref().is_some_and(is_going_on)
            || !self.copies.values().all(is_settled)
            || self.is_removed
    }

    /// Notes in `file` that the copy of `project` is `state` now. If that fails, this record is as
    /// before too.
    pub(super) fn note(
        &mut self,
        file: &Path,
        project: &ProjectName,
        state: Option<State>,
    ) -> Result<(), Error> {
        let before = replace(&mut self.copy_mut(project).state, state);
        let written = self.write(file);
        if written.is_err() {
            self.copy_mut(project).state = before;
        }
        written
    }
}

/// The leads that have a directory in `dir`, which has those of one kind. If nobody can tell, that is
/// in the log.
fn leads_in(dir: &Path, key: impl FnMut(ProjectName) -> LeadKey) -> Vec<LeadKey> {
    let names = names_in(dir).unwrap_or_else(|error| {
        let error = describe(&file_error(dir, &error));
        tracing::error!(error, "could not find out what the leads left");
        Vec::new()
    });
    names.into_iter().map(key).collect()
}

/// The entries of `dir` that are named like a project or a group. There are none if it is not there.
pub(crate) fn names_in(dir: &Path) -> io::Result<Vec<ProjectName>> {
    let entries = match fs::read_dir(dir) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut names = Vec::new();
    for entry in entries {
        // Nook has made nothing with another name.
        names.extend(
            entry?
                .file_name()
                .to_str()
                .and_then(|name| name.parse().ok()),
        );
    }
    Ok(names)
}

#[cfg(test)]
mod tests;
