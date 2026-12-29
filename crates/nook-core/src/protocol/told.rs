//! Which tasks an answer tells of, and in which project. The [engine](crate::engine::Engine) needs
//! both to say of each of them why it waits now, and not why it waited when that was recorded.
//!
//! The tests compare both with the examples of all messages, so whoever adds a message with a task
//! hears that it is missing here.

use super::{LeadKey, Request, Response};
use crate::project::ProjectName;
use crate::status::TaskReport;

impl Request {
    /// The project that this is about, if it is one.
    #[rustfmt::skip]
    pub(crate) fn project(&self) -> Option<&ProjectName> {
        match self {
            Self::Run(new) => Some(&new.project),
            // One line for each request, in the order of the protocol.
            Self::RunAll { project, .. }
            | Self::Attach { project, .. }
            | Self::FinishSession { project, .. }
            | Self::ShowChanges { project, .. }
            | Self::Wait { project, .. }
            | Self::Interrupt { project, .. }
            | Self::StopTask { project, .. }
            | Self::ListTasks { project, .. }
            | Self::ShowTask { project, .. }
            | Self::ReadText { project, .. }
            | Self::CountOperations { project, .. }
            | Self::ListCommits { project, .. }
            | Self::ShowHistory { project, .. }
            | Self::ChangeTask { project, .. }
            | Self::EditPrompt { project, .. }
            | Self::DeclineResume { project, .. }
            | Self::PlanBehind { project, .. }
            | Self::CleanTask { project, .. }
            | Self::DropTask { project, .. }
            | Self::DecideTask { project, .. }
            | Self::RecheckTask { project, .. }
            | Self::UpdateTask { project, .. }
            | Self::RetryTask { project, .. }
            | Self::ResumeTask { project, .. }
            | Self::PlanFix { project, .. }
            | Self::FixTask { project, .. }
            | Self::ListIssues { project, .. }
            | Self::ReadIssue { project, .. }
            | Self::SyncIssues { project, .. }
            | Self::PlanIssues { project, .. }
            | Self::PlanAgreement { project, .. }
            | Self::AgreeToIssue { project, .. }
            | Self::StartConversation { project, .. }
            | Self::PlanPullRequest { project, .. }
            | Self::OpenPullRequest { project, .. }
            | Self::PlanMerge { project, .. }
            | Self::MergePullRequest { project, .. }
            | Self::ClosePullRequest { project, .. }
            | Self::RerunCi { project, .. }
            | Self::DraftIssue { project, .. }
            | Self::OpenIssue { project, .. }
            | Self::Subscribe { project, .. }
            | Self::DeleteLogs { project, .. }
            | Self::RenameProject { project, .. }
            | Self::ArrangeProject { project, .. }
            | Self::ListAgents { project, .. }
            | Self::RemoveProject { project, .. }
            | Self::StopProject { project, .. }
            | Self::StartProject { project, .. }
            | Self::AllowRetries { project, .. }
            | Self::ShowProjectHistory { project, .. } => Some(project),
            Self::StartLead { lead }
            | Self::ShowLead { lead }
            | Self::ListLeadTasks { lead, .. }
            | Self::ShowLeadSuggestions { lead }
            | Self::ShowLeadPlan { lead, .. }
            | Self::LetLead { lead, .. }
            | Self::AddLeadPlan { lead, .. }
            | Self::TurnDownLeadPlan { lead, .. }
            | Self::AttachLead { lead, .. }
            | Self::ClearLead { lead }
            | Self::ReadLeadLog { lead, .. } => match lead {
                LeadKey::Project(project) => Some(project),
                LeadKey::Group(_) => None,
            },
            _ => None,
        }
    }
}

impl Response {
    /// Every task that this tells of.
    pub fn tasks_mut(&mut self) -> Vec<&mut TaskReport> {
        match self {
            Self::Task(task) => vec![task],
            Self::TaskDecided { task, .. } | Self::PullRequest { task, .. } => vec![task],
            Self::TaskDetails(details) => vec![&mut details.task],
            Self::TaskCleaned(ended) => vec![&mut ended.task],
            Self::TaskDropped(ended) => vec![&mut ended.task],
            Self::Tasks { tasks, .. }
            | Self::BehindChanged { tasks }
            | Self::IssuesSynced { tasks, .. } => tasks.iter_mut().collect(),
            Self::TasksRequested { tasks } => tasks.iter_mut().map(|it| &mut it.task).collect(),
            Self::FileApplied {
                created, changed, ..
            } => {
                let all = created.iter_mut().chain(changed);
                all.map(|it| &mut it.task).collect()
            }
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests;
