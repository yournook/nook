//! What a client gets that talks with the lead of a project or a group.

use std::path::PathBuf;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use super::copy::Change;
use super::did::LeadDid;
use super::key::LeadKey;
use super::record::Known;
use crate::event::unix_millis;
use crate::project::ProjectName;
use crate::project::lead_may::LeadMay;
use crate::queue::Priority;
use crate::reach::Reached;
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

/// How the lead of a project or a group stands now, or about a second ago.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeadMark {
    /// Whose lead it is. In JSON, this is the field `project` or the field `group`.
    #[serde(flatten)]
    pub of: LeadKey,
    pub state: LeadState,
}

/// How the lead of a project or a group stands, also if nobody has talked with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeadStatus {
    /// Whose lead it is. In JSON, this is the field `project` or the field `group`.
    #[serde(flatten)]
    pub of: LeadKey,
    /// What a person reads for the project or the group.
    pub label: String,
    /// The projects that the next talk gives it to read.
    pub reads: Vec<Reached>,
    /// `None` if nobody can tell, and then `error` says why.
    pub state: Option<LeadState>,
    /// `None` without a conversation: before the first talk, and after one was cleared.
    pub lead: Option<Lead>,
    /// As [`Lead::plans`], if there is no `lead`, and what keeps Nook from beginning a conversation by
    /// itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plans: Vec<String>,
    /// The numbers of the earlier conversations, which can still be read, the first one first.
    pub cleared: Vec<u32>,
    /// When each of these ended, for those of which somebody can tell.
    #[serde(default)]
    pub ends: Vec<LeadEnd>,
    pub error: Option<String>,
}

/// When a conversation that is over has ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeadEnd {
    pub conversation: u32,
    /// If Nook did not record it, when the lead printed something for the last time.
    #[serde(rename = "ended_at_ms", with = "unix_millis")]
    pub ended_at: SystemTime,
}

/// A conversation that was just cleared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClearedLead {
    /// Its number, with which it can be read.
    pub conversation: u32,
    /// As [`Lead::said`], what nobody was told yet, and then as [`Lead::plans`].
    pub said: Vec<String>,
    /// As [`Lead::changes`].
    pub changes: Vec<LeadChange>,
    /// As [`Lead::tasks`].
    pub tasks: Vec<LeadTask>,
    /// As [`Lead::did`], what nobody has seen yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub did: Vec<LeadDid>,
}

/// The copy of the repository of one project that a lead reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeadCopy {
    pub project: ProjectName,
    /// What a person reads for the project.
    pub label: String,
    /// The branch whose files it has.
    pub branch: String,
    /// The commit whose files it has. `None` if it is not complete now or cannot be read.
    pub commit: Option<String>,
    /// Why it does not have the last commit, or none, if Nook knows that. This is for a person.
    pub why: Option<String>,
}

/// A lead as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lead {
    /// The number of the conversation, from 1 on.
    pub conversation: u32,
    /// The name of the agent.
    pub agent: String,
    /// What it reads: one for the lead of a project, and one for each project of a group.
    pub copies: Vec<LeadCopy>,
    /// Whether its program runs. If it does not, the next talk starts it.
    pub is_running: bool,
    /// What may still run of a program that is over for Nook, which could not stop it. The next talk
    /// tries that again and is refused if it cannot.
    pub still_runs: Option<String>,
    /// What a person has to know, each a sentence: why the conversation is a new one, why the program
    /// ended, what it started and left, and what happened to the copy.
    pub said: Vec<String>,
    /// The plans that wait for the person now, each a sentence, also those of an earlier conversation.
    /// Unlike what is in `said`, one that is missing here does not wait anymore.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plans: Vec<String>,
    /// `false` if Nook knows that it hears nothing from it, or that it heard nothing from its last
    /// program and has not heard this one yet. `said` tells that too.
    pub can_make_tasks: bool,
    /// What the lead has changed in this conversation, the first change first. Nothing of it is in the
    /// copy or in the repository.
    pub changes: Vec<LeadChange>,
    /// The tasks that the lead has made in this conversation, as they are now, the first one first.
    pub tasks: Vec<LeadTask>,
    /// What it may do without being asked.
    #[serde(default, skip_serializing_if = "LeadMay::is_nothing")]
    pub may: LeadMay,
    /// What it did without being asked in this conversation, the first first, and before that what
    /// nobody has seen of the earlier ones. Only the last of them are kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub did: Vec<LeadDid>,
}

/// A task that a lead asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskedTask {
    /// The ID of this call. The same one never makes a second task.
    pub call: String,
    /// What the agent calls the project, or `None` for the only one that its lead has.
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

/// A plan of several tasks that a lead has drafted, for the daemon to check and to keep.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskedPlan {
    /// The ID of this call. The same one never makes a second plan.
    pub call: String,
    /// As in [`AskedTask`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    /// A file of tasks that an agent wrote, which nobody has checked.
    pub toml: String,
}

/// Which issues a lead wants to read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskedIssues {
    /// As in [`AskedTask`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    /// Those after the one with this number, or all if missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<u64>,
}

/// A list of tasks that a lead suggests from issues, for the daemon to check and to keep.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskedSuggestion {
    /// The ID of this call. The same one never makes a second list.
    pub call: String,
    /// As in [`AskedTask`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    pub tasks: Vec<SuggestedTask>,
    /// The issues that the lead was given and suggests no task for.
    pub left_out: Vec<LeftIssue>,
}

/// A task that a lead suggests. An agent wrote the texts, which nobody has checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuggestedTask {
    /// The number of its issue.
    pub issue: u64,
    pub title: String,
    /// What its agent is told after the text of the issue.
    pub prompt: String,
    /// What the task is for.
    pub goal: String,
    pub done_when: String,
    /// Why it can begin now.
    pub reason: String,
    /// The issues of the same list whose tasks have to be done before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<u64>,
    /// The tasks that are there already and have to be done before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after_tasks: Vec<TaskId>,
    #[serde(default, skip_serializing_if = "Priority::is_normal")]
    pub priority: Priority,
}

/// An issue for which a lead suggests no task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeftIssue {
    pub issue: u64,
    pub reason: String,
    /// Whether it could begin, and only the list had no room for it. The lead hears of it again then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_room: bool,
}

impl LeftIssue {
    /// The line that says so in a list.
    pub(crate) fn line(&self) -> String {
        format!("left out #{}: {}", self.issue, one_line(&self.reason))
    }
}

/// Which stopped tasks a lead wants to read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskedStopped {
    /// As in [`AskedTask`]. Without a `task`, `None` is for all that the lead has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    /// The one to read with its logs and its changes, or `None` for a list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskId>,
}

/// What a lead can do by itself with a task that stopped. There is nothing here that approves, merges,
/// drops, or answers a question for a permission, so a lead cannot ask for that.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskedStepKind {
    Retry,
    Fix,
    Update,
    /// Leaves the task to the person, with what the lead found out.
    Leave,
}

/// What a lead wants to do with a task that stopped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskedStep {
    /// The ID of this call. The same one never acts twice.
    pub call: String,
    /// As in [`AskedTask`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    pub task: TaskId,
    pub step: AskedStepKind,
    /// Why, for the person. An agent wrote it, which nobody has checked. This also holds for the text.
    pub reason: String,
    /// What the agent of the task is told, which only a fix has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// A plan that a lead has drafted, as it stands now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeadPlan {
    /// The number of the conversation in which it was drafted.
    pub conversation: u32,
    /// Its number in the conversation, from 1 on.
    pub number: u32,
    pub project: ProjectName,
    /// What a person reads for the project.
    pub label: String,
    /// The file of tasks, as the lead wrote it. It can have control characters in it.
    pub toml: String,
    pub state: PlanState,
    /// The command with which the person sees it and decides, on the machine of the daemon. That of the
    /// lead of a project is for the directory of the project.
    pub command: String,
    /// What the agents of its tasks cannot do that the lead can expect of them. Only the answer to the
    /// lead that drafts it has this.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<String>,
}

/// These tasks by their numbers, such as `task 3` or `tasks 3, 4`.
#[must_use]
pub fn tasks_in_words(tasks: &[TaskId]) -> String {
    let numbers: Vec<_> = tasks.iter().map(ToString::to_string).collect();
    let word = if tasks.len() == 1 { "task" } else { "tasks" };
    format!("{word} {}", numbers.join(", "))
}

/// What became of a plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum PlanState {
    /// It waits for the person.
    Open,
    /// The person said no. They can still agree.
    TurnedDown,
    /// The lead has drafted a later one for the same project, which counts instead.
    Replaced { by: u32 },
    /// The person agreed, and these are its tasks.
    Added { tasks: Vec<TaskId> },
}

/// Something that the lead has changed, and that Nook has taken away and keeps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeadChange {
    /// Its number in the conversation, from 1 on.
    pub number: u32,
    /// What a person reads for the project whose copy it was in. `None` if it was beside the copies or
    /// nobody can tell.
    pub label: Option<String>,
    /// What changed, relative to the repository, or to the directory with the copies. A directory that
    /// is new has a `/` at its end, and `.git` is the Git directory of the lead. A path can have control
    /// characters in it.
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

impl LeadChange {
    /// What a client gets of `change`, in a conversation that `knows` these projects.
    pub(crate) fn new(change: Change, knows: &[Known]) -> Self {
        let (paths, more_paths) = cut(change.paths, PATHS);
        let (problems, more_problems) = cut(change.problems, PATHS);
        Self {
            number: change.number,
            label: { change.project }.map(|project| label_of(&project, knows)),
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

/// What a person reads for `project`: what a conversation that `knows` these projects calls it, or its
/// internal name.
pub(crate) fn label_of(project: &ProjectName, knows: &[Known]) -> String {
    let found = knows.iter().find(|it| it.name == *project);
    found.map_or_else(|| project.to_string(), |it| it.label.clone())
}

/// The first `most` of the `paths`, and how many more there are.
pub(super) fn cut(mut paths: Vec<String>, most: usize) -> (Vec<String>, usize) {
    let more = paths.len().saturating_sub(most);
    paths.truncate(most);
    (paths, more)
}

#[cfg(test)]
mod tests;
