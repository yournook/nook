use nook_protocol::protocol::Request;
use serde::{Deserialize, Serialize};

/// What a device may do. Each includes the one before it.
///
/// With [`Rights::Decide`], a device can send a text to the agent of a task that exists, and that
/// agent can run commands. So only [`Rights::Look`] keeps a device from having something run on the computer.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Rights {
    Look,
    #[default]
    Decide,
    Everything,
}

impl Rights {
    /// The least first. An app shows them in this order, with the default one chosen.
    pub const ALL: [Self; 3] = [Self::Look, Self::Decide, Self::Everything];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Look => "Look",
            Self::Decide => "Look and decide",
            Self::Everything => "Everything",
        }
    }

    #[must_use]
    pub fn explanation(self) -> &'static str {
        match self {
            Self::Look => "See the tasks, the reasons, and the changes.",
            Self::Decide => {
                "Also approve, reject, merge, and drop, and send an agent back to work. An agent \
                 can run anything on this computer."
            }
            Self::Everything => "Also start tasks and talk to agents.",
        }
    }

    /// Everything that a device may do, for a place where the other rights are not beside it.
    #[must_use]
    pub fn in_full(self) -> &'static str {
        match self {
            Self::Look => self.explanation(),
            Self::Decide => {
                "See the tasks, the reasons, and the changes, approve, reject, merge, and drop, and \
                 send an agent back to work. An agent can run anything on the computer."
            }
            Self::Everything => {
                "See the tasks, the reasons, and the changes, approve, reject, merge, and drop, \
                 start tasks, and talk to agents. An agent can run anything on the computer."
            }
        }
    }

    /// The computer asks this for every request. An app can ask it too, to show no button that the
    /// computer would refuse.
    #[must_use]
    pub fn allows(self, request: &Request) -> bool {
        needed(request).is_some_and(|needed| self >= needed)
    }
}

/// `None` if no device may send it. There is no wildcard, so that nobody can add a request without
/// deciding this.
fn needed(request: &Request) -> Option<Rights> {
    Some(match request {
        Request::Hello { .. }
        | Request::Ping
        | Request::ShowChanges { .. }
        | Request::Wait { .. }
        | Request::ListTasks { .. }
        | Request::ShowTask { .. }
        | Request::ReadText { .. }
        | Request::CountOperations { .. }
        | Request::ListCommits { .. }
        | Request::ShowHistory { .. }
        | Request::ListIssues { .. }
        | Request::ReadIssue { .. }
        | Request::Subscribe { .. }
        | Request::Unsubscribe { .. }
        | Request::WatchUsage
        | Request::RefreshUsage
        | Request::WatchProjects
        | Request::ListProjects { dir: None }
        | Request::ListAgents { .. }
        | Request::ListAccounts => Rights::Look,

        Request::DecideTask { .. }
        | Request::Interrupt { .. }
        | Request::StopTask { .. }
        | Request::DeclineResume { .. }
        | Request::RecheckTask { .. }
        | Request::UpdateTask { .. }
        | Request::RetryTask { .. }
        | Request::ResumeTask { .. }
        | Request::PlanFix { .. }
        | Request::FixTask { .. }
        | Request::PlanPullRequest { .. }
        | Request::OpenPullRequest { .. }
        | Request::PlanMerge { .. }
        | Request::MergePullRequest { .. }
        | Request::CleanTask { .. }
        | Request::DropTask { .. } => Rights::Decide,

        // With a directory, these two say what is at any path of the computer.
        Request::ListProjects { dir: Some(_) }
        | Request::FindProject { .. }
        | Request::FindRepositories { .. }
        | Request::ProposeProject { .. }
        | Request::AddProject { .. }
        | Request::RenameProject { .. }
        | Request::ArrangeProject { .. }
        | Request::RemoveProject { .. }
        | Request::StopProject { .. }
        | Request::StartProject { .. }
        | Request::AddGroup { .. }
        | Request::RenameGroup { .. }
        | Request::RemoveGroup { .. }
        | Request::RefreshProjects
        | Request::Run(_)
        | Request::ChangeTask { .. }
        | Request::EditPrompt { .. }
        | Request::Attach { .. }
        | Request::FinishSession { .. }
        | Request::StartConversation { .. }
        | Request::StartLead { .. }
        | Request::AttachLead { .. }
        | Request::ClearLead { .. }
        | Request::SyncIssues { .. }
        | Request::PlanAgreement { .. }
        | Request::AgreeToIssue { .. }
        | Request::DraftIssue { .. }
        | Request::OpenIssue { .. }
        | Request::ClosePullRequest { .. }
        | Request::AddAccount { .. }
        | Request::UseAccount(_)
        | Request::RenameAccount { .. }
        | Request::RemoveAccount { .. }
        | Request::DeleteLogs { .. } => Rights::Everything,

        // Only the program of an agent says something about itself, and only the computer restarts
        // its daemon.
        Request::HearAgent { .. } | Request::RestartDaemon => return None,
    })
}
