//! How long a client waits for the daemon.
//!
//! The daemon or the network can hang without a word, for example when a laptop has slept
//! while `ssh` was connected. So every request has a limit, except for those that wait for
//! something without an end.

use std::error::Error;
use std::fmt;
use std::io::{self, BufRead as _, BufReader};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use nook_core::protocol::{Request, Response};

use crate::{is_late, parse, send};

/// How often a client that waits looks whether the answer is still wanted.
const LOOK: Duration = Duration::from_millis(100);

/// For what the daemon answers from its memory, its database, or the repository. The disk
/// can be busy, and another request can hold a lock.
const SHORT: Duration = Duration::from_mins(1);

/// For what runs the commands of the user, asks GitHub, or pushes. The longest limits that
/// the daemon has for these are ten minutes, and it does several of them for one request.
const LONG: Duration = Duration::from_mins(30);

/// How long a client waits while nothing comes. Each byte that comes makes it begin again, so
/// a slow network does not end a long answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Patience(Option<Duration>);

impl Patience {
    /// Between two pieces of a text. The daemon reads each of them only when the one before
    /// was taken.
    pub(crate) const BETWEEN_PIECES: Self = Self(Some(SHORT));

    /// How long the daemon may need for the answer to `request`.
    pub(crate) fn for_answer(request: &Request) -> Self {
        Self(match request {
            // They are answered once a task has ended, or go on until the client leaves.
            Request::Wait { .. }
            | Request::StopTask { .. }
            | Request::StopProject { now: true, .. }
            | Request::FinishSession { .. }
            | Request::Attach { .. }
            | Request::AttachLead { .. }
            | Request::Subscribe { .. }
            | Request::WatchUsage
            | Request::AddAccount { .. }
            | Request::WatchProjects
            | Request::TryGates { .. }
            // The user sets the limit of the teardown, up to days.
            | Request::CleanTask { .. }
            | Request::DropTask { .. }
            // The agent decides how long it waits.
            | Request::HearAgent { .. } => None,
            Request::Run(_)
            | Request::RunAll { .. }
            | Request::DecideTask { .. }
            | Request::RecheckTask { .. }
            | Request::UpdateTask { .. }
            | Request::ResumeTask { .. }
            | Request::RetryTask { .. }
            | Request::FixTask { .. }
            | Request::PlanFix { .. }
            | Request::ListIssues { .. }
            | Request::ReadIssue { .. }
            | Request::SyncIssues { .. }
            | Request::PlanIssues { .. }
            | Request::PlanAgreement { .. }
            | Request::AgreeToIssue { .. }
            | Request::StartConversation { .. }
            | Request::PlanPullRequest { .. }
            | Request::OpenPullRequest { .. }
            | Request::PlanMerge { .. }
            | Request::MergePullRequest { .. }
            | Request::ClosePullRequest { .. }
            | Request::RerunCi { .. }
            | Request::DraftIssue { .. }
            | Request::OpenIssue { .. }
            | Request::RefreshUsage
            | Request::RemoveAccount { .. }
            | Request::DeleteLogs { .. }
            | Request::FindRepositories { .. }
            | Request::ProposeProject { .. }
            | Request::AddProject { .. }
            | Request::RemoveProject { .. }
            | Request::StopProject { now: false, .. }
            | Request::StartProject { .. }
            | Request::AllowRetries { .. }
            // These wait until nobody else looks at the copy of the repository, which can be large.
            | Request::StartLead { .. }
            | Request::ShowLead { .. }
            | Request::ListLeads
            | Request::ListLeadTasks { .. }
            | Request::AddLeadTask { .. }
            | Request::DraftLeadPlan { .. }
            | Request::ReadLeadIssues { .. }
            | Request::SuggestLeadTasks { .. }
            | Request::ReadStoppedTasks { .. }
            | Request::TakeSmallStep { .. }
            | Request::ShowLeadSuggestions { .. }
            | Request::ShowLeadPlan { .. }
            | Request::LetLead { .. }
            | Request::AddLeadPlan { .. }
            | Request::TurnDownLeadPlan { .. }
            | Request::ClearLead { .. } => Some(LONG),
            Request::Hello { .. }
            | Request::Ping
            | Request::ShowChanges { .. }
            | Request::Interrupt { .. }
            | Request::ListTasks { .. }
            | Request::ShowTask { .. }
            | Request::ReadText { .. }
            | Request::ReadLeadLog { .. }
            | Request::CountOperations { .. }
            | Request::ListCommits { .. }
            | Request::ShowHistory { .. }
            | Request::ShowProjectHistory { .. }
            | Request::ChangeTask { .. }
            | Request::EditPrompt { .. }
            | Request::DeclineResume { .. }
            | Request::PlanBehind { .. }
            | Request::ListProjects { .. }
            | Request::FindProject { .. }
            | Request::RenameProject { .. }
            | Request::ArrangeProject { .. }
            | Request::AddGroup { .. }
            | Request::RenameGroup { .. }
            | Request::RemoveGroup { .. }
            | Request::ListAgents { .. }
            | Request::ListAccounts
            | Request::UseAccount(_)
            | Request::RenameAccount { .. }
            | Request::RefreshProjects
            | Request::RestartDaemon => Some(SHORT),
        })
    }

    /// Sends `request` and waits for the answer for as long as `goes_on` says yes.
    pub(crate) fn exchange(
        self,
        reader: &mut BufReader<UnixStream>,
        request: &Request,
        goes_on: impl FnMut() -> bool,
    ) -> io::Result<Response> {
        send(reader, request)?;
        self.receive(reader, goes_on)
    }

    /// Waits for the next response for as long as `goes_on` says yes. It fails with
    /// [`io::ErrorKind::TimedOut`] if nothing comes for too long.
    pub(crate) fn receive(
        self,
        reader: &mut BufReader<UnixStream>,
        mut goes_on: impl FnMut() -> bool,
    ) -> io::Result<Response> {
        let look = self.0.map_or(LOOK, |limit| limit.min(LOOK));
        // macOS refuses it on a connection that the daemon has closed. What it has sent
        // before can still be read, and nothing waits there.
        let _ = reader.get_ref().set_read_timeout(Some(look));
        let mut line = Vec::new();
        let mut heard = Instant::now();
        loop {
            let before = line.len();
            match reader.read_until(b'\n', &mut line) {
                Ok(_) => return parse(&line),
                Err(error) if !is_late(&error) => return Err(error),
                Err(_) => {}
            }
            if line.len() > before {
                heard = Instant::now();
            }
            if !goes_on() {
                return Err(io::Error::other(NotWanted));
            }
            if self.0.is_some_and(|limit| heard.elapsed() >= limit) {
                let late = "nothing came for too long";
                return Err(io::Error::new(io::ErrorKind::TimedOut, late));
            }
        }
    }
}

/// The error of a client that has given up on purpose.
#[derive(Debug)]
pub struct NotWanted;

impl NotWanted {
    /// Whether `error` comes from that.
    #[must_use]
    pub fn is_reason_of(error: &anyhow::Error) -> bool {
        error.chain().any(|cause| {
            let within = cause.downcast_ref().and_then(io::Error::get_ref);
            within.is_some_and(<dyn Error + Send + Sync>::is::<Self>)
        })
    }
}

impl fmt::Display for NotWanted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the answer is not wanted anymore")
    }
}

impl Error for NotWanted {}

#[cfg(test)]
mod tests;
