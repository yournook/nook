//! What a client gets that talks with the lead of a project.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::copy::Change;
use crate::project::ProjectName;
use crate::task::{Task, TaskId, TaskState};
use crate::text::one_line;

/// How many paths of one change a client gets.
const PATHS: usize = 50;

/// What a lead does now, for a person. It can be wrong for a while.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeadState {
    /// It waits for the person, who has seen all of it.
    Waiting,
    /// It has answered while nobody was there, and nobody has looked at that yet.
    Answered,
    Working,
    /// It is in the middle of an answer and has said that it needs the person, for a permission or a choice.
    Asking,
}

/// How the lead of a project stands, also if nobody has talked with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeadStatus {
    pub project: ProjectName,
    /// What a person reads for the project.
    pub label: String,
    /// `None` if nobody can tell, and then `error` says why.
    pub state: Option<LeadState>,
    /// `None` without a conversation: before the first talk, and after one was cleared.
    pub lead: Option<Lead>,
    /// The numbers of the earlier conversations, which can still be read, the first one first.
    pub cleared: Vec<u32>,
    pub error: Option<String>,
}

/// A conversation that was just cleared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClearedLead {
    /// Its number, with which it can be read.
    pub conversation: u32,
    /// As [`Lead::said`], what nobody was told yet.
    pub said: Vec<String>,
    /// As [`Lead::changes`].
    pub changes: Vec<LeadChange>,
    /// As [`Lead::tasks`].
    pub tasks: Vec<LeadTask>,
}

/// The lead of a project, as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lead {
    /// The number of the conversation, from 1 on.
    pub conversation: u32,
    /// The name of the agent.
    pub agent: String,
    /// The branch whose files it reads.
    pub branch: String,
    /// The commit whose files it reads. `None` if its copy of the repository is not complete now.
    pub commit: Option<String>,
    /// Whether its program runs. If it does not, the next talk starts it.
    pub is_running: bool,
    /// What may still run of a program that is over for Nook, which could not stop it. The next talk
    /// tries that again and is refused if it cannot.
    pub still_runs: Option<String>,
    /// What a person has to know, each a sentence: why the conversation is a new one, why the program
    /// ended, what it started and left, and what happened to the copy.
    pub said: Vec<String>,
    /// `false` if Nook knows that it hears nothing from it, or that it heard nothing from its last
    /// program and has not heard this one yet. `said` tells that too.
    pub can_make_tasks: bool,
    /// What the lead has changed in this conversation, the first change first. Nothing of it is in the
    /// copy or in the repository.
    pub changes: Vec<LeadChange>,
    /// The tasks that the lead has made in this conversation, as they are now, the first one first.
    pub tasks: Vec<LeadTask>,
}

/// A task that a lead asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskedTask {
    /// The ID of this call. The same one never makes a second task.
    pub call: String,
    /// What the agent calls the project, or `None` for that of its lead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    /// What an agent wrote, which nobody has checked. This also holds for the prompt.
    pub title: String,
    pub prompt: String,
}

/// The answer to a lead that has made a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddedTask {
    #[serde(flatten)]
    pub task: LeadTask,
    /// Why it is in its state, such as what it waits for.
    pub reason: String,
}

/// A task that a lead has made, as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeadTask {
    #[serde(rename = "task")]
    pub id: TaskId,
    pub project: ProjectName,
    /// What a person reads for the project.
    pub label: String,
    pub title: String,
    pub state: TaskState,
}

impl LeadTask {
    pub(crate) fn new(project: &ProjectName, label: &str, task: &Task) -> Self {
        Self {
            id: task.id,
            project: project.clone(),
            label: label.to_owned(),
            title: task.title(),
            state: task.state,
        }
    }

    /// The line that says in a conversation that it was made.
    #[must_use]
    pub fn line(&self) -> String {
        let state = self.state.as_str().replace('_', " ");
        let (label, title) = (one_line(&self.label), one_line(&self.title));
        format!("+ task {} for {label} · {title} · {state}", self.id)
    }
}

/// Something that the lead has changed, and that Nook has taken away and keeps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeadChange {
    /// Its number in the conversation, from 1 on.
    pub number: u32,
    /// What changed, relative to the repository. A directory that is new has a `/` at its end, and
    /// `.git` is the Git directory of the lead. A path can have control characters in it.
    pub paths: Vec<String>,
    /// How many more paths changed.
    pub more_paths: usize,
    /// Why nobody can tell what changed. There are no paths then.
    pub not_compared: Option<String>,
    /// The first of the repositories in `files`, relative to that, by the names under which Git does
    /// not find them. A path can have control characters in it.
    pub repositories: Vec<String>,
    /// The first of what could not be moved as usual, looked at, or hidden from Git, each a sentence.
    pub problems: Vec<String>,
    /// How many more problems there are.
    pub more_problems: usize,
    /// The directory with everything that was in the copy.
    pub files: PathBuf,
}

impl From<Change> for LeadChange {
    fn from(change: Change) -> Self {
        let (paths, more_paths) = cut(change.paths, PATHS);
        let (problems, more_problems) = cut(change.problems, PATHS);
        Self {
            number: change.number,
            paths,
            more_paths,
            not_compared: change.not_compared,
            repositories: cut(change.repositories, PATHS).0,
            problems,
            more_problems,
            files: change.files,
        }
    }
}

/// The first `most` of the `paths`, and how many more there are.
pub(super) fn cut(mut paths: Vec<String>, most: usize) -> (Vec<String>, usize) {
    let more = paths.len().saturating_sub(most);
    paths.truncate(most);
    (paths, more)
}

#[cfg(test)]
mod tests;
