//! Which tasks an answer tells of, and in which project. The engine needs both to say of each of
//! them why it waits now, and not why it waited when that was recorded.

use super::{Request, Response};
use crate::project::ProjectName;
use crate::status::TaskReport;

impl Request {
    #[rustfmt::skip]
    #[must_use]
    pub fn project(&self) -> Option<&ProjectName> {
        match self {
            Self::Run(new) => Some(&new.project),
            Self::Attach { project, .. }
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
            | Self::PlanAgreement { project, .. }
            | Self::AgreeToIssue { project, .. }
            | Self::StartConversation { project, .. }
            | Self::PlanPullRequest { project, .. }
            | Self::OpenPullRequest { project, .. }
            | Self::PlanMerge { project, .. }
            | Self::MergePullRequest { project, .. }
            | Self::HoldMerge { project, .. }
            | Self::ClosePullRequest { project, .. }
            | Self::DraftIssue { project, .. }
            | Self::OpenIssue { project, .. }
            | Self::Subscribe { project, .. }
            | Self::Unsubscribe { project }
            | Self::DeleteLogs { project, .. }
            | Self::RenameProject { project, .. }
            | Self::ArrangeProject { project, .. }
            | Self::ListAgents { project, .. }
            | Self::RemoveProject { project, .. }
            | Self::StopProject { project, .. }
            | Self::StartProject { project, .. }
            | Self::UpdateBase { project, .. } => Some(project),
            Self::StartLead { of } | Self::AttachLead { of, .. } | Self::ClearLead { of } => {
                of.project()
            }
            Self::OpenTerminal { of, .. }
            | Self::AttachTerminal { of, .. }
            | Self::CloseTerminal { of } => Some(&of.project),
            _ => None,
        }
    }
}

impl Response {
    pub fn tasks_mut(&mut self) -> Vec<&mut TaskReport> {
        match self {
            Self::Task(task) | Self::TaskDecided { task, .. } | Self::PullRequest { task, .. } => {
                vec![task]
            }
            Self::TaskDetails(details) => vec![&mut details.task],
            Self::TaskCleaned(ended) => vec![&mut ended.task],
            Self::TaskDropped(ended) => vec![&mut ended.task],
            Self::Tasks { tasks, .. } | Self::IssuesSynced { tasks, .. } => {
                tasks.iter_mut().collect()
            }
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests;
