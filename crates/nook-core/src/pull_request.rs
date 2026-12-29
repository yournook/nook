//! Pushing the branch of a task and opening a pull request for it on GitHub.
//!
//! Nook pushes only what the gates ran on: the recorded commit, named by its hash,
//! and only while the branch still points to it. It pushes to `origin`, never
//! forces, and never merges on its own. The user can have Nook merge or close a pull
//! request, see [`end`].
//!
//! GitHub is asked through [`crate::github`]. `git` and `gh` run with the environment of the login shell and without that of the
//! project, whose `[env]` is made for the agent.
//!
//! Nook does both on its own when a task has passed, see `scheduler/push.rs`, and when the
//! user asks for it.
//!
//! Nothing is recorded before GitHub has told which pull request has the commit. A
//! push that was cut short is therefore simply done again: Git pushes only what is
//! missing, and a pull request that is open for the branch is used and not opened
//! twice.

mod alike;
mod answer;
mod base;
mod by_hand;
pub(crate) mod closing;
mod end;
pub(crate) mod event;
mod job;
#[cfg(test)]
mod malformed;
pub(crate) mod merged;
mod readiness;
pub(crate) mod rerun;
mod status;
mod succession;

use std::fmt::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Error;
use crate::bases::{has_commit, is_ancestor};
use crate::branch::ensure_at;
use crate::conversation::quote;
use crate::environment::Environment;
use crate::event::{CheckOutcome, PullRequest, Verdict};
use crate::git::{Hooks, git, git_with_remote, without_logins};
use crate::github::{GitHub, REMOTE, parse_url, query_value, repository_of, run};
use crate::issue::Issue;
use crate::lock::ProjectLock;
use crate::status::TaskDetails;
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskId, TaskState};
use crate::text::plain;

pub(crate) use answer::{BATCH, kept_of_comment, read_statuses, statuses};
pub use base::BaseBranch;
pub(crate) use by_hand::{is_as_before, opened_by_hand};
pub use closing::{
    AppliedRule, CloseRule, ClosedInQueue, Closing, DropRule, NotDropped, RETRY, RetryComment,
    RuleReport, RuleRetries, WONTFIX,
};
pub use end::{MergeMethod, MergePlan, MergeTarget};
pub(crate) use end::{merge_target, no_open_pull_request};
pub(crate) use job::{Job, take_job_ends};
pub use job::{JobEnd, JobEnded};
pub use readiness::{Checks, Open, Readiness};
pub(crate) use readiness::{about_other_commits, readiness, was_there_before_the_last_push};
pub use rerun::{CiRerun, RerunAnswer};
pub(crate) use status::problems;
pub use status::{
    Comment, Conflict, Mergeability, Problem, PullRequestCheck, PullRequestCheckOutcome,
    PullRequestState, PullRequestStatus, PullRequestUnreachable, Review, ReviewVerdict, Rules,
    cut_off, reviews_said,
};
pub use succession::CheckSource;

/// How long a push may take. A hook of the repository can run meanwhile.
const PUSH_TIMEOUT: Duration = Duration::from_mins(10);

/// How long getting the base branch from GitHub may take.
const FETCH_TIMEOUT: Duration = Duration::from_mins(2);

/// How long a fetch waits before each new try while another worktree is being made.
const FETCH_PAUSES: [Duration; 4] = [
    Duration::from_millis(50),
    Duration::from_millis(200),
    Duration::from_millis(800),
    Duration::from_millis(3200),
];

/// How many characters the text of a pull request can have. GitHub refuses a longer one.
const LONGEST_BODY: usize = 65_536;

/// Where a push goes and what it brings. The user confirms it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    /// The repository on GitHub, as `owner/name`.
    pub repository: String,
    /// The branch that the pull request is to be merged into.
    pub base: String,
    /// The commit to push, which is the one that the gates ran on.
    pub commit: String,
    /// The open pull request of the branch, or `None` if one will be opened.
    pub pull_request: Option<u64>,
    /// Why it is too early, if it is: an earlier task whose changes the branch has is not
    /// merged, or has other ones now. The user can insist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub early: Option<String>,
}

/// What opening a pull request for a task would do. The answer to
/// [`Request::PlanPullRequest`](crate::protocol::Request::PlanPullRequest).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// What the user has to confirm.
    pub target: Target,
    /// The branch that is pushed, under the same name.
    pub branch: String,
    /// How many commits GitHub does not have yet, as far as the repository knows.
    pub commits: u64,
    /// How many of them are not from the task but were on its base branch already.
    pub from_base: u64,
    /// The title of the open pull request, or one for a new pull request.
    pub title: String,
    /// The text that Nook writes into a new pull request.
    pub body: String,
}

impl Task {
    /// The commit that a pull request of the task lacks: one with changes that passed, and
    /// that Nook has not pushed to the pull request yet. One that was closed without a merge
    /// lacks every commit, because another one can take its place.
    ///
    /// # Errors
    ///
    /// Fails if the task is not Passed, if it changed nothing, and if its pull request has
    /// the commit.
    pub fn commit_to_push(&self) -> Result<&str, Error> {
        let (id, state) = (self.id, self.state);
        if state != TaskState::Passed {
            return Err(Error::other(format!(
                "task {id} is {state}, and only a passed task gets a pull request"
            )));
        }
        let commit = self.commit.as_deref().ok_or_else(|| {
            Error::other(format!(
                "task {id} changed nothing, so there is nothing for a pull request"
            ))
        })?;
        let status = self.pull_request_status.as_ref();
        let is_closed = status.is_some_and(|status| status.state == PullRequestState::Closed);
        match &self.pull_request {
            Some(pull_request) if pull_request.commit == commit && !is_closed => {
                Err(Error::other(format!(
                    "pull request #{} already has every commit of task {id}",
                    pull_request.number
                )))
            }
            _ => Ok(commit),
        }
    }
}

/// Whether Nook may push `task` without being asked: its pull request lacks a commit that
/// passed, or there is none yet. One that is closed or merged is left to the user, unless
/// they let the agent do the task again after it was closed. So is a push that failed. One
/// that needs other tasks waits for them, see [`Task::too_early`].
pub(crate) fn is_left_to_nook(task: &Task, history: &History) -> bool {
    let state = task.pull_request_status.as_ref().map(|known| known.state);
    lacks_commit(task)
        && task.too_early().is_none()
        && match state {
            None | Some(PullRequestState::Open) => true,
            Some(PullRequestState::Closed) => history.replaces_closed,
            Some(PullRequestState::Merged) => false,
        }
}

/// Whether a commit of `task` passed that no pull request has, and no push of it failed.
pub(crate) fn lacks_commit(task: &Task) -> bool {
    let pull_request = task.pull_request.as_ref();
    let pushed = pull_request.map(|pull_request| &pull_request.commit);
    task.state == TaskState::Passed
        && task.push_failed.is_none()
        && task.commit.is_some()
        && task.commit.as_ref() != pushed
}

/// The task to push and what that needs.
#[derive(Debug)]
pub(crate) struct Push<'a> {
    pub(crate) id: TaskId,
    /// Any path inside the repository.
    pub(crate) repo: &'a Path,
    /// The lock file of the project.
    pub(crate) lock: &'a Path,
    /// The base branch of the project.
    pub(crate) base: &'a str,
    /// The environment of the login shell.
    pub(crate) environment: &'a Environment,
}

impl Push<'_> {
    /// Finds out what [`Push::open`] would do. Asks GitHub and changes nothing there.
    /// `details` are those of the task.
    pub(crate) fn plan(
        &self,
        store: &mut EventStore,
        details: &TaskDetails,
    ) -> Result<Plan, Error> {
        let (task, target, open) = self.find(store)?;
        // What GitHub named as its own is there, although no remote branch knows it.
        let seen = store.history(self.id)?.bases.on_github(self.repo)?;
        let missing = |commit: &str| {
            let remotes = format!("--remotes={REMOTE}");
            let mut args = vec!["rev-list", "--count", commit, "--not", &remotes];
            args.extend(seen.iter().map(String::as_str));
            git(self.repo, args)
                .text()
                .map(|count| count.trim().parse().unwrap_or(0))
        };
        let from_base = match &details.diff {
            Some(diff) => missing(&diff.base_commit)?,
            None => 0,
        };
        Ok(Plan {
            commits: missing(&target.commit)?,
            from_base,
            title: open.map_or_else(|| task.title(), |open| open.title),
            body: body_for(details),
            branch: task.branch,
            target,
        })
    }

    /// Pushes the task and opens a pull request, if `target` is still what would
    /// happen. The project lock is not held meanwhile. Records the pull request.
    pub(crate) fn open(
        &self,
        store: &mut EventStore,
        details: &TaskDetails,
        target: &Target,
        title: &str,
        draft: bool,
    ) -> Result<(Task, PullRequest), Error> {
        let (task, found, open) = self.find(store)?;
        // One that is open by now, although there was none, is from an earlier try.
        let is_same = target.pull_request.is_none() || target.pull_request == found.pull_request;
        let found = Target {
            pull_request: target.pull_request,
            ..found
        };
        if !is_same || found != *target {
            return Err(Error::other(format!(
                "task {} would go elsewhere than you confirmed, so nothing was pushed; look at it \
                 again",
                self.id
            )));
        }
        if open.is_none() && title.trim().is_empty() {
            return Err(Error::other("a pull request needs a title"));
        }
        self.push(&task.branch, &target.commit)?;
        let opened = match open {
            Some(open) => Ok(open),
            None => self.github(&target.repository).open(&json!({
                "title": title.trim(),
                "head": task.branch,
                "base": target.base,
                "body": body_for(details),
                "draft": draft,
            })),
        };
        let opened = opened.map_err(|source| {
            Error::failed(
                format!(
                    "{} was pushed, but no pull request was opened; try again to open it",
                    task.branch
                ),
                source,
            )
        })?;
        let pull_request = opened.with(target.commit.clone());
        let before = task
            .pull_request
            .as_ref()
            .zip(task.pull_request_status.clone());
        let events = store.events(self.id)?;
        let status = before
            .filter(|(known, status)| {
                known.number == pull_request.number && status.state == PullRequestState::Open
            })
            .map(|(_, status)| status.after_push(pull_request.commit.clone(), &events));
        store.record_push(self.id, pull_request.clone(), status)?;
        tracing::info!(task = %self.id, url = pull_request.url, "pushed the task to its pull request");
        Ok((task, pull_request))
    }

    /// Pushes the task without being asked: what [`Push::plan`] finds, to the pull
    /// request of the task if it has one. Fails with [`Error::MergedAlready`] as `p` does.
    pub(crate) fn open_unasked(
        &self,
        store: &mut EventStore,
        details: &TaskDetails,
    ) -> Result<(), Error> {
        let (task, target, found) = self.look(store)?;
        let title = match found {
            Some(Found::Merged(merged)) => {
                return Err(Self::follow_merged(store, &task, merged, target.commit));
            }
            Some(Found::Open(open)) => open.title,
            None => task.title(),
        };
        if let Some(early) = target.early {
            return Err(Error::other(format!("it is too early: {early}")));
        }
        if let Some(PullRequest { number, .. }) = details.pull_request
            && target.pull_request != Some(number)
            && !store.history(self.id)?.replaces_closed
        {
            return Err(Error::other(format!(
                "pull request #{number} is not open anymore, so nothing was pushed"
            )));
        }
        self.open(store, details, &target, &title, false)?;
        Ok(())
    }

    /// The task, where it would be pushed, and the open pull request of its branch.
    ///
    /// Fails with [`Error::MergedAlready`] if a person had the commit merged already: another pull
    /// request would show it again.
    fn find(&self, store: &mut EventStore) -> Result<(Task, Target, Option<Opened>), Error> {
        let (task, target, found) = self.look(store)?;
        let open = match found {
            Some(Found::Merged(merged)) => {
                return Err(Self::follow_merged(store, &task, merged, target.commit));
            }
            Some(Found::Open(open)) => Some(open),
            None => None,
        };
        Ok((task, target, open))
    }

    /// Records that the pull request `merged`, which a person had merged with `commit`, is that of
    /// `task`, unless something new is known about the task. This can be the only time that Nook hears
    /// of it: once Git has removed the remote branch, nothing says anymore that somebody has pushed the
    /// commit. Whoever follows it hears of the merge next, and closes the task.
    ///
    /// Nothing is recorded if Nook follows it already: that would forget that it was merged, and which
    /// commit it had. One that was closed is asked about again only after a record.
    ///
    /// Returns why nothing is pushed.
    fn follow_merged(store: &mut EventStore, task: &Task, merged: Opened, commit: String) -> Error {
        let already = Error::MergedAlready {
            number: merged.number,
            id: task.id,
        };
        let known = { task.pull_request.as_ref() }.filter(|known| known.number == merged.number);
        let status = task.pull_request_status.as_ref();
        let was_closed = status.is_some_and(|status| status.state == PullRequestState::Closed);
        if known.is_some() && !was_closed {
            return already;
        }
        let pull_request = merged.with(known.map_or(commit, |known| known.commit.clone()));
        tracing::info!(task = %task.id, url = pull_request.url, "a person had it merged already");
        store
            .record_push_if(task.id, pull_request, None, |now| is_as_before(now, task))
            .map_or_else(|error| error, |_| already)
    }

    /// The task, where it would be pushed, and what GitHub has of its branch.
    fn look(&self, store: &EventStore) -> Result<(Task, Target, Option<Found>), Error> {
        let (task, commit) = {
            let _lock = ProjectLock::acquire(self.lock)?;
            let task = store.task(self.id)?;
            let commit = task.commit_to_push()?.to_owned();
            ensure_at(self.repo, self.id, &task.branch, &commit, "pushed")?;
            (task, commit)
        };
        let repository = repository_of(self.repo)?;
        let github = self.github(&repository);
        let found = github.find(&task.branch, |merged| {
            self.has_merged(merged, &task, &commit)
        })?;
        let mut early = task.too_early();
        if early.is_none() && self.shows_others(store)? {
            early = Some(format!(
                "it would show changes that were merged already; `nook task update {}` brings the \
                 branch up to date",
                self.id
            ));
        }
        let target = Target {
            repository,
            base: self.base.to_owned(),
            commit,
            pull_request: match &found {
                Some(Found::Open(open)) => Some(open.number),
                Some(Found::Merged(_)) | None => None,
            },
            early,
        };
        Ok((task, target, found))
    }

    /// Whether the `merged` pull request brought `commit` of `task` into the base branch, or is the one
    /// that Nook follows. Somebody can have pushed more on top before the merge, so that is fetched.
    ///
    /// Fails if nobody can tell: another pull request could show again what was merged already.
    fn has_merged(&self, merged: &Listed, task: &Task, commit: &str) -> Result<bool, Error> {
        let (number, last) = (merged.opened.number, &merged.head.sha);
        let is_followed = { task.pull_request.as_ref() }.is_some_and(|it| it.number == number);
        if !is_followed && merged.base.name != self.base {
            return Ok(false);
        }
        fetch(self.repo, self.environment, last)
            .and_then(|()| is_ancestor(self.repo, commit, last))
            .map_err(|error| {
                let unknown = format!(
                    "pull request #{number} was merged, and Nook cannot tell whether it has the last \
                     commit of task {}, so nothing was pushed; try again when that can be found out",
                    self.id
                );
                Error::failed(unknown, error)
            })
    }

    fn github<'b>(&'b self, repository: &'b str) -> GitHub<'b> {
        GitHub {
            environment: self.environment,
            repository,
        }
    }

    /// Pushes `commit` to `branch`. Git refuses it if that would lose a commit on
    /// GitHub. Nothing else is pushed, whatever the settings say.
    fn push(&self, branch: &str, commit: &str) -> Result<(), Error> {
        let failed = |detail: String| {
            Error::other(format!(
                "{branch} was not pushed, and nothing was forced: {detail}"
            ))
        };
        let refs = format!("{commit}:refs/heads/{branch}");
        let push = [
            "push",
            "--porcelain",
            "--no-follow-tags",
            "--recurse-submodules=no",
            REMOTE,
            &refs,
        ];
        let git = git_with_remote(Hooks::On, self.environment, self.repo, push);
        let output = run(git, &[], PUSH_TIMEOUT).map_err(|error| failed(error.to_string()))?;
        if output.status.success() {
            return Ok(());
        }
        Err(failed(push_failure(
            &String::from_utf8_lossy(&output.stdout),
            &String::from_utf8_lossy(&output.stderr),
        )))
    }
}

/// Why a push failed, from what `git push --porcelain` printed.
fn push_failure(stdout: &str, stderr: &str) -> String {
    // A refused ref is on a line `!`, the refs, and why, with tabs between them.
    let refused = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("!\t")?.split('\t').nth(1));
    let noise = ["To ", "hint:", "error: failed to push some refs"];
    let said = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !noise.iter().any(|noise| line.starts_with(noise)));
    let all: Vec<&str> = refused.chain(said).collect();
    if all.is_empty() {
        "git said nothing about it".to_owned()
    } else {
        without_logins(&all.join(" "))
    }
}

/// The repository on GitHub that `pull_request` is in.
pub(crate) fn repository_with(pull_request: &PullRequest) -> Option<String> {
    let (repository, _) = pull_request.url.rsplit_once("/pull/")?;
    parse_url(repository)
}

/// Gets `commit` from GitHub, unless the repository `repo` has it. No ref of the
/// repository changes.
pub(crate) fn fetch(repo: &Path, environment: &Environment, commit: &str) -> Result<(), Error> {
    fetch_within(FETCH_TIMEOUT, repo, environment, commit)
}

/// The same with another limit than [`FETCH_TIMEOUT`].
pub(crate) fn fetch_within(
    limit: Duration,
    repo: &Path,
    environment: &Environment,
    commit: &str,
) -> Result<(), Error> {
    fetch_with(limit, repo, environment, commit, std::thread::sleep)
}

/// Like [`fetch_within`], but calls `pause` before each new try. The `limit` is for all of them.
///
/// While `git worktree add` makes a worktree, its `HEAD` names no commit for a moment. Git looks
/// at every worktree at the end of a fetch, and fails then. So a task that starts would let the
/// fetch of another one fail.
fn fetch_with(
    limit: Duration,
    repo: &Path,
    environment: &Environment,
    commit: &str,
    mut pause: impl FnMut(Duration),
) -> Result<(), Error> {
    if has_commit(repo, commit)? {
        return Ok(());
    }
    let args = [
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-write-fetch-head",
        "--no-recurse-submodules",
        "--no-auto-maintenance",
        REMOTE,
        commit,
    ];
    let failed = |detail: String| Error::git("fetch", detail);
    let started = Instant::now();
    let left = || limit.saturating_sub(started.elapsed());
    let mut pauses = FETCH_PAUSES.into_iter();
    let output = loop {
        let git = git_with_remote(Hooks::Off, environment, repo, args);
        let output = run(git, &[], left()).map_err(|error| failed(error.to_string()))?;
        if output.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&output.stderr);
        if !said.contains("bad object worktrees/") {
            break output;
        }
        let has_time = |wait: &Duration| left().checked_sub(*wait).is_some();
        match pauses.next().filter(has_time) {
            Some(wait) => pause(wait),
            None => break output,
        }
    };
    // The remote writes some of it, and a task that cannot start tells its agent.
    let said = plain(&String::from_utf8_lossy(&output.stderr));
    let said: Vec<&str> = said.lines().map(str::trim).collect();
    Err(failed(without_logins(said.join(" ").trim())))
}

/// What was asked, how the gates of the run ended that the state is from, and who approved
/// it. If that is longer than GitHub takes, what was asked is cut, and the text says so.
fn body_for(details: &TaskDetails) -> String {
    let checks = details.checks.iter();
    let gates: Vec<String> = checks
        .filter(|check| check.run == details.checked_run())
        .map(|check| {
            let mark = match check.result.outcome {
                CheckOutcome::Passed => "✓",
                CheckOutcome::Failed | CheckOutcome::TimedOut => "✗",
            };
            format!("{mark} {}", check.result.name)
        })
        .collect();
    let gates = if gates.is_empty() {
        "none".to_owned()
    } else {
        gates.join(" ")
    };
    let approved = match details.decision.as_ref().map(|decision| &decision.verdict) {
        Some(Verdict::Approved {
            reason: Some(reason),
        }) => format!("by a person: {reason}"),
        Some(_) => "by a person".to_owned(),
        None => "nothing needed a person".to_owned(),
    };
    let mut checked = format!("Checked by Nook:\n\n- gates: {gates}\n- approved: {approved}\n");
    checked.push_str(&earlier_runs(details));

    let issue = details.issue.as_ref();
    let mut prompts = prompts(details);
    let body = compose(issue, &checked, &prompts);
    if body.chars().count() <= LONGEST_BODY {
        return body;
    }
    checked
        .push_str("- cut: what was asked is too long for a pull request, so a part is missing\n");
    for at in (0..prompts.len()).rev() {
        let length = compose(issue, &checked, &prompts).chars().count();
        let text = &mut prompts[at].text;
        let kept = (text.chars().count() + LONGEST_BODY).saturating_sub(length);
        *text = text.chars().take(kept).collect();
    }
    compose(issue, &checked, &prompts)
}

/// Says how many runs the task had, if it had more than one, and which of them were fixes.
fn earlier_runs(details: &TaskDetails) -> String {
    let runs = details.runs;
    if runs == 1 {
        return String::new();
    }
    let fixes = details.agent_runs.iter().filter(|run| !run.fix.is_empty());
    let fixes: Vec<u32> = fixes.map(|run| run.run).collect();
    if fixes.is_empty() {
        return format!("- runs: {runs}\n");
    }
    let fixes = named(&fixes);
    format!("- runs: {runs}, with a prompt that Nook wrote to fix something in {fixes}\n")
}

/// A part of what was asked, as it is in the text of a pull request.
struct Prompt {
    /// The name of the closed block that the text is in, or `None` if it is at the top of
    /// the pull request.
    heading: Option<String>,
    text: String,
}

/// What a person asked for in the last run and in the first one, the last one first. A run for
/// which they wrote nothing, such as a resume without a text, does not count.
///
/// The last one only adds to the first, so both are there. The prompt of a fix is not: Nook
/// wrote it, and it has logs and comments of others in it.
fn prompts(details: &TaskDetails) -> Vec<Prompt> {
    let issue = details.issue.as_ref();
    let runs = details.agent_runs.iter();
    let asked: Vec<(u32, String)> = runs
        .filter_map(|run| {
            // The user can have added several texts for a run, also for one that Nook began.
            let parts = details.asked.iter();
            let parts = parts.filter(|part| part.run == Some(run.run));
            let mut parts: Vec<&str> = parts.map(|part| part.text.trim()).collect();
            if parts.is_empty() {
                // It has the words of an earlier run again.
                parts.push(run.asked()?.trim());
            }
            let prompt = parts.join("\n\n");
            let added = issue.map_or(&*prompt, |issue| added_to(issue, &prompt));
            Some((run.run, added.to_owned()))
        })
        .collect();
    let (Some((_, first)), Some((_, last))) = (asked.first(), asked.last()) else {
        return Vec::new();
    };
    let block = |prompt: &str, text: String| {
        let runs = asked.iter().filter(|(_, other)| *other == prompt);
        let runs: Vec<u32> = runs.map(|(run, _)| *run).collect();
        let heading = if details.agent_runs.len() == 1 {
            "Prompt".to_owned()
        } else {
            format!("Prompt of {}", named(&runs))
        };
        Prompt {
            heading: Some(heading),
            text,
        }
    };
    if issue.is_some() {
        let top = Prompt {
            heading: None,
            text: first.clone(),
        };
        if last == first {
            return vec![top];
        }
        let only_the_issue = "Only the text of the issue.";
        let text = if last.is_empty() {
            only_the_issue
        } else {
            last
        };
        return vec![block(last, text.to_owned()), top];
    }
    if last == first {
        return vec![block(last, last.clone())];
    }
    // Markdown that the last one leaves open, such as a code block, ends with the quote and
    // does not hide the first one.
    vec![block(last, quote(last)), block(first, quote(first))]
}

/// `runs` as a person names them, such as `runs 1, 2 and 4`.
fn named(runs: &[u32]) -> String {
    let runs: Vec<String> = runs.iter().map(u32::to_string).collect();
    match runs.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("runs {} and {last}", rest.join(", ")),
        _ => format!("run {}", runs.concat()),
    }
}

/// The text of a pull request. A prompt is for the agent, so it is in a closed block. It
/// comes last, because Markdown that it leaves open, such as a code block, would hide what
/// follows.
fn compose(issue: Option<&Issue>, checked: &str, prompts: &[Prompt]) -> String {
    let mut body = issue.map_or_default(|issue| format!("Closes #{}.\n\n", issue.number));
    let mut blocks = String::new();
    for Prompt { heading, text } in prompts.iter().filter(|prompt| !prompt.text.is_empty()) {
        let _ = match heading {
            None => write!(body, "{text}\n\n"),
            Some(heading) => write!(
                blocks,
                "\n<details>\n<summary>{heading}</summary>\n\n{text}\n\n</details>\n"
            ),
        };
    }
    body + checked + &blocks
}

/// What the user added to the text of `issue`, or the whole `prompt` if they changed that
/// text. The pull request has a link to the issue, and the text of a stranger could
/// mention people or close other issues from there.
fn added_to<'a>(issue: &Issue, prompt: &'a str) -> &'a str {
    prompt
        .strip_prefix(&issue.text())
        .filter(|added| added.is_empty() || added.starts_with(char::is_whitespace))
        .unwrap_or(prompt)
        .trim()
}

/// A pull request as GitHub tells it.
#[derive(Debug, Deserialize)]
struct Opened {
    number: u64,
    html_url: String,
    title: String,
}

impl Opened {
    /// What is recorded of it once it has `commit`.
    fn with(self, commit: String) -> PullRequest {
        PullRequest {
            number: self.number,
            url: self.html_url,
            title: self.title,
            commit,
        }
    }
}

/// The pull request that a branch has already.
#[derive(Debug)]
enum Found {
    Open(Opened),
    /// It was merged and has the commit that was asked for, so there is nothing to push.
    Merged(Opened),
}

impl Found {
    fn into_opened(self) -> Opened {
        match self {
            Self::Open(opened) | Self::Merged(opened) => opened,
        }
    }
}

/// One of the pull requests of a branch, as GitHub lists them.
#[derive(Debug, Deserialize)]
struct Listed {
    #[serde(flatten)]
    opened: Opened,
    state: ListedState,
    /// When it was merged. GitHub calls such a one closed too. An answer without this says nothing
    /// about a merge, so it is refused.
    #[serde(deserialize_with = "Option::deserialize")]
    merged_at: Option<String>,
    head: Head,
    base: Base,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ListedState {
    Open,
    Closed,
}

/// The last commit of a pull request.
#[derive(Debug, Deserialize)]
struct Head {
    sha: String,
}

/// The branch that a pull request is for.
#[derive(Debug, Deserialize)]
struct Base {
    #[serde(rename = "ref")]
    name: String,
}

impl GitHub<'_> {
    /// The open pull request of `branch`, or else the first merged one that `has_it`, which is asked
    /// only if none is open. One that was closed says nothing about a commit. One of a branch with the
    /// same name in a fork is another one.
    fn find(
        &self,
        branch: &str,
        has_it: impl Fn(&Listed) -> Result<bool, Error>,
    ) -> Result<Option<Found>, Error> {
        let owner = self.repository.split('/').next().unwrap_or_default();
        let head = query_value(&format!("{owner}:{branch}"));
        let mut listed: Vec<Listed> = self.get(&format!("pulls?state=all&head={head}"))?;
        if let Some(open) = listed.iter().position(|it| it.state == ListedState::Open) {
            return Ok(Some(Found::Open(listed.swap_remove(open).opened)));
        }
        for merged in listed.into_iter().filter(|it| it.merged_at.is_some()) {
            if has_it(&merged)? {
                return Ok(Some(Found::Merged(merged.opened)));
            }
        }
        Ok(None)
    }

    fn open(&self, request: &Value) -> Result<Opened, Error> {
        self.send("POST", "pulls", request)
    }
}

#[cfg(test)]
mod tests;
