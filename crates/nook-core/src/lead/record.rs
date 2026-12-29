//! `lead.json`, what the next daemon has to know of a lead.

use std::fs;
use std::io::{self, ErrorKind};
use std::mem::replace;
use std::path::{Path, PathBuf};

use nook_agent::Kind;
use serde::{Deserialize, Serialize};

use crate::error::describe;
use crate::event::{AccountUsed, ProcessGroupStarted};
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::resume::Conversation;
use crate::task_git::file_error;
use crate::worktree::is_gone;
use crate::{Error, private};

/// What `lead.json` has. It is written before each step that a daemon could die in, so what is in
/// memory never says more than the file.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Record {
    /// `None` if Nook has made no copy, or has removed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) copy: Option<State>,
    /// The branch whose files the copy has, or is to get if it has none.
    #[serde(default)]
    pub(crate) branch: String,
    /// Why the copy does not have the last commit, a sentence. It holds until the next update, and is
    /// not news as `said` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) behind: Option<String>,
    /// The number of the last conversation, or 0 if there was none.
    #[serde(default)]
    pub(crate) last: u32,
    /// The conversation that the next talk goes on in, if there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) talk: Option<Talk>,
    /// What a person has to know and was not told yet, each a sentence.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) said: Vec<String>,
    /// Whether a program got a message without ever saying anything through its hook. It holds until a
    /// later one says something, and is not news as `said` is.
    #[serde(default)]
    pub(crate) is_silent: bool,
    /// Whether the project was removed. Then nobody goes on in the conversation, also not in a later
    /// project of the same name, and the copy goes once the program is over.
    #[serde(default)]
    pub(crate) is_removed: bool,
}

/// A conversation with the lead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Talk {
    /// Its number, from 1 on.
    pub(crate) number: u32,
    /// The name of the agent.
    pub(crate) agent: String,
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
}

impl Talk {
    /// A new one, of which only its `number` is known.
    pub(crate) fn new(number: u32) -> Self {
        Self {
            number,
            agent: String::new(),
            kind: None,
            account: None,
            session: None,
            transcript: None,
            has_message: false,
            is_answered: false,
            lost: None,
            process: None,
            is_over: false,
        }
    }

    /// Takes in that the program is about to run in `process`.
    pub(crate) fn begin(&mut self, process: ProcessGroupStarted) {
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
                "could not read {}, which says what Nook has to know of the lead of this project; \
                 repair it, or move it away to begin anew, and Nook keeps what is in the copy",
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

    /// The records of all leads, also of those whose project is removed. One that cannot be read is in
    /// the log, and keeps nobody from the others. Whoever talks with that lead is told why.
    pub(crate) fn read_all(nook: &NookDir) -> Vec<(ProjectName, Self)> {
        let names = match names_in(&nook.leads()) {
            Ok(names) => names,
            Err(error) => {
                let error = describe(&file_error(&nook.leads(), &error));
                tracing::error!(error, "could not find out what the leads left");
                return Vec::new();
            }
        };
        let records = names.into_iter().filter_map(|name| {
            let record = Self::read(&nook.lead_record(&name)).inspect_err(|error| {
                let error = describe(error);
                tracing::error!(project = %name, error, "could not look after a lead");
            });
            Some((name, record.ok()?))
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

    /// The number of the conversation that gets what is found in the copy.
    pub(crate) fn conversation(&self) -> u32 {
        let last = self.last.max(1);
        self.talk.as_ref().map_or(last, |talk| talk.number)
    }

    /// The commit whose files the copy has, if it has those of one.
    pub(crate) fn commit(&self) -> Option<&str> {
        match &self.copy {
            Some(State::At { commit, .. }) => Some(commit),
            _ => None,
        }
    }

    /// Whether nobody has talked with the lead yet, or all of that is over.
    pub(crate) fn is_empty(&self) -> bool {
        self.talk.is_none() && self.copy.is_none()
    }

    /// Whether something was going on when it was written: a program ran, the copy was being
    /// changed, or the project was removed.
    pub(crate) fn is_unfinished(&self) -> bool {
        let is_settled = matches!(self.copy, None | Some(State::At { .. }));
        let ran = self.talk.as_ref().is_some_and(|it| it.process.is_some());
        ran || !is_settled || self.is_removed
    }

    /// Notes in `file` that the copy is `copy` now. If that fails, this record is as before too.
    pub(super) fn note(&mut self, file: &Path, copy: Option<State>) -> Result<(), Error> {
        let before = replace(&mut self.copy, copy);
        let written = self.write(file);
        if written.is_err() {
            self.copy = before;
        }
        written
    }
}

/// The projects that have a directory in `leads`.
fn names_in(leads: &Path) -> io::Result<Vec<ProjectName>> {
    let entries = match fs::read_dir(leads) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut names = Vec::new();
    for entry in entries {
        // Nook has made no directory with another name.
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
