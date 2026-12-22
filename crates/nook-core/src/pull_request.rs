//! Pushing the branch of a task and opening a pull request for it on GitHub.
//!
//! Nook pushes only what the gates ran on: the recorded commit, named by its hash,
//! and only while the branch still points to it. It pushes to `origin`, never
//! forces, and never merges on its own. The user can have Nook merge or close a pull
//! request, see [`end`].
//!
//! GitHub is asked through `gh`, the GitHub CLI, which brings the login. `git` and
//! `gh` run with the environment of the login shell and without that of the
//! project, whose `[env]` is made for the agent.
//!
//! Nook does both on its own when a task has passed, see `scheduler/push.rs`, and when the
//! user asks for it.
//!
//! Nothing is recorded before GitHub has told which pull request has the commit. A
//! push that was cut short is therefore simply done again: Git pushes only what is
//! missing, and a pull request that is open for the branch is used and not opened
//! twice.

mod answer;
mod end;
pub(crate) mod event;
#[cfg(test)]
mod malformed;
pub(crate) mod protocol;
mod readiness;
mod status;

use std::fmt::Write as _;
use std::io;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt as _;
use tokio::runtime::Handle;
use tokio::time::timeout;

use crate::Error;
use crate::bases::{Bases, has_commit};
use crate::branch::ensure_at;
use crate::conversation::quote;
use crate::environment::Environment;
use crate::event::{CheckOutcome, PullRequest, RecordedEvent, Verdict};
use crate::fix::replaces_closed;
use crate::git::{git_line, run_git, set_up, set_up_with_hooks, without_logins};
use crate::issue::Issue;
use crate::lock::ProjectLock;
use crate::spawn::spawn;
use crate::status::TaskDetails;
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};

pub(crate) use answer::{BATCH, kept_of_comment};
pub use end::{MergeMethod, MergePlan, MergeTarget};
pub(crate) use end::{merge_target, no_open_pull_request, to_close, to_merge};
pub use readiness::{Checks, Open, Readiness, Stop};
pub(crate) use readiness::{about_other_commits, readiness, was_there_before_the_last_push};
pub(crate) use status::problems;
pub use status::{
    Comment, Conflict, Mergeability, Problem, PullRequestCheck, PullRequestCheckOutcome,
    PullRequestState, PullRequestStatus, PullRequestUnreachable, Review, ReviewVerdict, Rules,
    reviews_said,
};

/// The remote that Nook pushes to.
const REMOTE: &str = "origin";

/// How long a push may take. A hook of the repository can run meanwhile.
const PUSH_TIMEOUT: Duration = Duration::from_mins(10);

/// How long getting the base branch from GitHub may take.
const FETCH_TIMEOUT: Duration = Duration::from_mins(2);

/// How long GitHub may take to answer.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);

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

/// The commit that a pull request of a task lacks: one with changes that passed, and
/// that Nook has not pushed to the pull request yet. One that was closed without a merge
/// lacks every commit, because another one can take its place.
///
/// # Errors
///
/// Fails if the task is not Passed, if it changed nothing, and if its pull request has
/// the commit.
pub fn commit_to_push<'a>(
    (id, state): (TaskId, TaskState),
    commit: Option<&'a str>,
    pull_request: Option<&PullRequest>,
    status: Option<&PullRequestStatus>,
) -> Result<&'a str, Error> {
    if state != TaskState::Passed {
        return Err(Error::other(format!(
            "task {id} is {state}, and only a passed task gets a pull request"
        )));
    }
    let commit = commit.ok_or_else(|| {
        Error::other(format!(
            "task {id} changed nothing, so there is nothing for a pull request"
        ))
    })?;
    let is_closed = status.is_some_and(|status| status.state == PullRequestState::Closed);
    match pull_request {
        Some(pull_request) if pull_request.commit == commit && !is_closed => {
            Err(Error::other(format!(
                "pull request #{} already has every commit of task {id}",
                pull_request.number
            )))
        }
        _ => Ok(commit),
    }
}

/// Whether Nook may push `task` without being asked: its pull request lacks a commit that
/// passed, or there is none yet. One that is closed or merged is left to the user, unless
/// they let the agent do the task again after it was closed. So is a push that failed.
/// `events` are those of the task.
pub(crate) fn is_left_to_nook(task: &Task, events: &[RecordedEvent]) -> bool {
    let state = task.pull_request_status.as_ref().map(|known| known.state);
    lacks_commit(task)
        && match state {
            None | Some(PullRequestState::Open) => true,
            Some(PullRequestState::Closed) => replaces_closed(events),
            Some(PullRequestState::Merged) => false,
        }
}

/// Whether a commit of `task` passed that no pull request has, and no push of it failed.
pub(crate) fn lacks_commit(task: &Task) -> bool {
    let pull_request = task.pull_request.as_ref();
    let commit = commit_to_push(
        (task.id, task.state),
        task.commit.as_deref(),
        pull_request,
        None,
    );
    task.push_failed.is_none() && commit.is_ok()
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
    /// Finds out what [`Push::open`] would do. Asks GitHub and changes nothing.
    /// `details` are those of the task.
    pub(crate) fn plan(&self, store: &EventStore, details: &TaskDetails) -> Result<Plan, Error> {
        let (task, target, open) = self.find(store)?;
        // What GitHub named as its own is there, although no remote branch knows it.
        let seen = Bases::read(&store.events(self.id)?).on_github(self.repo)?;
        let missing = |commit: &str| {
            let remotes = format!("--remotes={REMOTE}");
            let mut args = vec!["rev-list", "--count", commit, "--not", &remotes];
            args.extend(seen.iter().map(String::as_str));
            run_git(self.repo, &args).map(|count| count.trim().parse().unwrap_or(0))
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
        let pull_request = PullRequest {
            number: opened.number,
            url: opened.html_url,
            title: opened.title,
            commit: target.commit.clone(),
        };
        let before = task
            .pull_request
            .as_ref()
            .zip(task.pull_request_status.clone());
        let status = before
            .filter(|(known, status)| {
                known.number == pull_request.number && status.state == PullRequestState::Open
            })
            .map(|(_, status)| status.after_push(pull_request.commit.clone()));
        store.record_push(self.id, pull_request.clone(), status)?;
        tracing::info!(task = %self.id, url = pull_request.url, "pushed the task to its pull request");
        Ok((task, pull_request))
    }

    /// Pushes the task without being asked: what [`Push::plan`] finds, to the pull
    /// request of the task if it has one.
    pub(crate) fn open_unasked(
        &self,
        store: &mut EventStore,
        details: &TaskDetails,
    ) -> Result<(), Error> {
        let Plan { target, title, .. } = self.plan(store, details)?;
        if let Some(PullRequest { number, .. }) = details.pull_request
            && target.pull_request != Some(number)
            && !replaces_closed(&store.events(self.id)?)
        {
            return Err(Error::other(format!(
                "pull request #{number} is not open anymore, so nothing was pushed"
            )));
        }
        self.open(store, details, &target, &title, false)?;
        Ok(())
    }

    /// The task, where it would be pushed, and the open pull request of its branch.
    fn find(&self, store: &EventStore) -> Result<(Task, Target, Option<Opened>), Error> {
        let (task, commit) = {
            let _lock = ProjectLock::acquire(self.lock)?;
            let task = store.task(self.id)?;
            let commit = commit_to_push(
                (task.id, task.state),
                task.commit.as_deref(),
                task.pull_request.as_ref(),
                task.pull_request_status.as_ref(),
            )?
            .to_owned();
            ensure_at(self.repo, self.id, &task.branch, &commit, "pushed")?;
            (task, commit)
        };
        let repository = repository_of(self.repo)?;
        let open = self.github(&repository).find(&task.branch)?;
        let target = Target {
            repository,
            base: self.base.to_owned(),
            commit,
            pull_request: open.as_ref().map(|open| open.number),
        };
        Ok((task, target, open))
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
        let mut git = Command::new("git");
        self.environment.apply_alone(&mut git);
        set_up_with_hooks(&mut git, self.repo);
        git.env("GIT_TERMINAL_PROMPT", "0").args([
            "push",
            "--porcelain",
            "--no-follow-tags",
            "--recurse-submodules=no",
            REMOTE,
            &refs,
        ]);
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
    if has_commit(repo, commit)? {
        return Ok(());
    }
    let mut git = Command::new("git");
    environment.apply_alone(&mut git);
    set_up(&mut git, repo);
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
    git.env("GIT_TERMINAL_PROMPT", "0").args(args);
    let failed = |detail: String| Error::git("fetch", detail);
    let output = run(git, &[], FETCH_TIMEOUT).map_err(|error| failed(error.to_string()))?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    Err(failed(without_logins(said.trim())))
}

/// The repository on GitHub that a push to [`REMOTE`] goes to.
pub(crate) fn repository_of(repo: &Path) -> Result<String, Error> {
    let no_remote = || {
        Error::other(
            "the repository has no remote \"origin\" to push to; add one with `git remote add \
             origin <url>`",
        )
    };
    if git_line(repo, &["config", "--get-regexp", r"^remote\.origin\."])?.is_none() {
        return Err(no_remote());
    }
    let urls = run_git(repo, &["remote", "get-url", "--push", "--all", REMOTE])?;
    let mut repositories = urls.lines().map(|url| {
        parse_url(url).ok_or_else(|| {
            Error::other(format!(
                "the remote \"origin\" is not on github.com, so there is no pull request: {}",
                without_logins(url)
            ))
        })
    });
    let first = repositories.next().ok_or_else(no_remote)??;
    // Git pushes to every one of them.
    if repositories.next().is_some() {
        return Err(Error::other(
            "the remote \"origin\" has several push URLs, and Nook pushes to one repository only",
        ));
    }
    Ok(first)
}

/// `owner/name` in the URL of a repository on GitHub.
fn parse_url(url: &str) -> Option<String> {
    let (host, path) = match url.split_once("://") {
        Some((scheme, rest)) => {
            ["https", "http", "ssh", "git"]
                .iter()
                .find(|known| scheme.eq_ignore_ascii_case(known))?;
            rest.split_once('/')?
        }
        None => url.split_once(':')?,
    };
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    let host = host.split_once(':').map_or(host, |(host, _)| host);
    ["github.com", "www.github.com", "ssh.github.com"]
        .iter()
        .find(|known| host.eq_ignore_ascii_case(known))?;
    let path = path.trim_matches('/');
    let (owner, name) = path.strip_suffix(".git").unwrap_or(path).split_once('/')?;
    let is_name = |name: &str| {
        let mut chars = name.chars();
        !matches!(name, "" | "." | "..")
            && chars.all(|char| char.is_ascii_alphanumeric() || "-_.".contains(char))
    };
    (is_name(owner) && is_name(name)).then(|| format!("{owner}/{name}"))
}

/// What was asked, how the gates of the run ended that the state is from, and who approved
/// it. If that is longer than GitHub takes, what was asked is cut, and the text says so.
fn body_for(details: &TaskDetails) -> String {
    let checks = details.checks.iter();
    let gates: Vec<String> = checks
        .filter(|check| check.run == details.checked_run())
        // The last run may have had no gate, and an earlier one checked something else.
        .filter(|check| Some(&check.result.commit) == details.commit.as_ref())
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

/// What a person asked for in the last run and in the first one, the last one first.
///
/// The last one only adds to the first, so both are there. The prompt of a fix is not: Nook
/// wrote it, and it has logs and comments of others in it.
fn prompts(details: &TaskDetails) -> Vec<Prompt> {
    let issue = details.issue.as_ref();
    let by_a_person = details.agent_runs.iter().filter(|run| run.fix.is_empty());
    let asked: Vec<(u32, &str)> = by_a_person
        .map(|run| {
            let prompt = run.prompt.as_deref().unwrap_or_default().trim();
            (
                run.run,
                issue.map_or(prompt, |issue| added_to(issue, prompt)),
            )
        })
        .collect();
    let (Some(&(_, first)), Some(&(_, last))) = (asked.first(), asked.last()) else {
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
            text: first.to_owned(),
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
        return vec![block(last, last.to_owned())];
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

/// One repository on GitHub, through `gh`.
pub(crate) struct GitHub<'a> {
    pub(crate) environment: &'a Environment,
    pub(crate) repository: &'a str,
}

impl GitHub<'_> {
    /// The open pull request of `branch`. One of a branch with the same name in a
    /// fork is another one.
    fn find(&self, branch: &str) -> Result<Option<Opened>, Error> {
        let owner = self.repository.split('/').next().unwrap_or_default();
        let head = query_value(&format!("{owner}:{branch}"));
        let found: Vec<Opened> = self.api(&format!("pulls?state=open&head={head}"), None)?;
        Ok(found.into_iter().next())
    }

    fn open(&self, request: &Value) -> Result<Opened, Error> {
        self.api("pulls", Some(request))
    }

    /// Asks for `path` of the repository, or sends `input` to it.
    pub(crate) fn api<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        input: Option<&Value>,
    ) -> Result<T, Error> {
        match input {
            Some(input) => self.send("POST", path, input),
            None => parsed(&self.read(path)?),
        }
    }

    /// Sends `input` to `path` of the repository with the HTTP method `method`.
    fn send<T: for<'de> Deserialize<'de>>(
        &self,
        method: &str,
        path: &str,
        input: &Value,
    ) -> Result<T, Error> {
        let path = format!("repos/{}/{path}", self.repository);
        let args = [&path, "--method", method, "--input", "-"];
        let output = self.call(&args, input.to_string().as_bytes())?;
        self.failure(&output)
            .map_or_else(|| parsed(&output.stdout), Err)
    }

    /// Asks for `path` of the repository, which is not JSON.
    fn read(&self, path: &str) -> Result<Vec<u8>, Error> {
        let path = format!("repos/{}/{path}", self.repository);
        let output = self.call(&[&path], &[])?;
        self.failure(&output).map_or(Ok(output.stdout), Err)
    }

    /// Runs `gh api` with `args`.
    fn call(&self, args: &[&str], input: &[u8]) -> Result<Output, Error> {
        let mut gh = Command::new("gh");
        self.environment
            .apply_alone(&mut gh)
            .env("GH_PROMPT_DISABLED", "1")
            .args(["api", "--hostname", "github.com"])
            .args(args);
        run(gh, input, ANSWER_TIMEOUT).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                Error::other(
                    "the GitHub CLI `gh` was not found; install it from https://cli.github.com and \
                     run `gh auth login`",
                )
            } else {
                Error::GitHub {
                    detail: error.to_string(),
                }
            }
        })
    }

    /// Why `gh` failed, if it did.
    fn failure(&self, output: &Output) -> Option<Error> {
        if output.status.success() {
            return None;
        }
        let said = String::from_utf8_lossy(&output.stderr);
        // `gh` ends with 4 if it has no login.
        if output.status.code() == Some(4) {
            return Some(Error::other(
                "you are not logged in to GitHub; run `gh auth login`",
            ));
        }
        if said.contains("(HTTP 404)") {
            return Some(Error::NoAccessToRepository {
                repository: self.repository.to_owned(),
            });
        }
        let lines = said
            .lines()
            .map(|line| line.trim().trim_start_matches("gh: "));
        let lines: Vec<&str> = lines.filter(|line| !line.is_empty()).collect();
        Some(Error::GitHub {
            detail: if lines.is_empty() {
                format!("gh {}", crate::error::describe_exit(output.status))
            } else {
                lines.join(" ")
            },
        })
    }
}

/// A field that GitHub always sends, and sends as `null` if there is nothing. Without this,
/// serde reads a field that is missing as `null`, and Nook would go on with an answer that
/// lost it.
pub(crate) fn nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(deserializer)
}

/// The JSON that GitHub answered.
fn parsed<T: for<'de> Deserialize<'de>>(answer: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(answer).map_err(|error| Error::GitHub {
        detail: format!("the answer cannot be read: {error}"),
    })
}

/// `text` as a value in the query of a URL.
fn query_value(text: &str) -> String {
    let encode = |byte: u8| match byte {
        b'-' | b'.' | b'_' | b'~' | b'/' => char::from(byte).to_string(),
        _ if byte.is_ascii_alphanumeric() => char::from(byte).to_string(),
        _ => format!("%{byte:02X}"),
    };
    text.bytes().map(encode).collect()
}

/// Runs `command` with `input` for at most `limit`. It is killed after that.
fn run(command: Command, input: &[u8], limit: Duration) -> io::Result<Output> {
    Handle::current().block_on(async {
        let mut command = tokio::process::Command::from(command);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = spawn(&mut command)?;
        let answer = async {
            if let Some(mut stdin) = child.stdin.take() {
                // A program that has ended already says itself why.
                let _ = stdin.write_all(input).await;
            }
            child.wait_with_output().await
        };
        timeout(limit, answer).await.unwrap_or_else(|_| {
            let seconds = limit.as_secs();
            let message = format!("no answer after {seconds} seconds");
            Err(io::Error::new(io::ErrorKind::TimedOut, message))
        })
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::io::ErrorKind;
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::Duration;

    use nook_test_support::{TempHome, TestRepo};
    use tokio::runtime::Builder;
    use tokio::task::spawn_blocking;

    use super::{
        added_to, body_for, commit_to_push, fetch, parse_url, push_failure, query_value, run,
    };
    use crate::config::OnFail;
    use crate::environment::Environment;
    use crate::event::{CheckOutcome, CheckResult, PullRequest};
    use crate::fix::Fault;
    use crate::git::without_logins;
    use crate::issue::Issue;
    use crate::status::{AgentReport, CheckReport, TaskDetails, TaskReport};
    use crate::task::{TaskId, TaskState};
    use crate::transition::transitions;

    #[test]
    fn a_program_that_does_not_read_its_input_is_stopped_after_the_limit() {
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        // More than fits into the pipe.
        let input = vec![b'x'; 1 << 20];
        let work = move || {
            let mut sleep = Command::new("sleep");
            sleep.arg("30");
            run(sleep, &input, Duration::from_millis(100))
        };
        let result = runtime.block_on(async { spawn_blocking(work).await });
        assert_eq!(result.unwrap().unwrap_err().kind(), ErrorKind::TimedOut);
    }

    #[test]
    fn only_a_passed_task_with_changes_that_were_not_pushed_has_something_to_push() {
        let id = TaskId::new(7).unwrap();
        let states: HashSet<TaskState> = transitions().map(|(_, _, to)| to).collect();
        assert!(states.contains(&TaskState::Passed));
        for state in states {
            let found = commit_to_push((id, state), Some("c2"), None, None);
            match found {
                Ok(commit) => assert_eq!((state, commit), (TaskState::Passed, "c2")),
                Err(error) => {
                    assert_eq!(
                        error.to_string(),
                        format!("task 7 is {state}, and only a passed task gets a pull request")
                    );
                    assert_ne!(state, TaskState::Passed);
                }
            }
        }

        let passed = (id, TaskState::Passed);
        let unchanged = commit_to_push(passed, None, None, None);
        assert_eq!(
            unchanged.unwrap_err().to_string(),
            "task 7 changed nothing, so there is nothing for a pull request"
        );
        let pushed = |commit: &str| PullRequest {
            number: 40,
            url: String::new(),
            title: String::new(),
            commit: commit.to_owned(),
        };
        assert_eq!(
            commit_to_push(passed, Some("c2"), Some(&pushed("c1")), None).unwrap(),
            "c2"
        );
        let up_to_date = commit_to_push(passed, Some("c2"), Some(&pushed("c2")), None);
        assert_eq!(
            up_to_date.unwrap_err().to_string(),
            "pull request #40 already has every commit of task 7"
        );
    }

    #[test]
    fn the_repository_is_found_in_every_form_of_a_github_url() {
        for url in [
            "https://github.com/yournook/nook",
            "https://github.com/yournook/nook.git",
            "https://github.com/yournook/nook/",
            "https://me:secret@GitHub.com/yournook/nook.git",
            "git@github.com:yournook/nook.git",
            "github.com:yournook/nook",
            "ssh://git@github.com/yournook/nook.git",
            "ssh://git@ssh.github.com:443/yournook/nook.git",
        ] {
            assert_eq!(parse_url(url).as_deref(), Some("yournook/nook"), "{url}");
        }
        for url in [
            "https://gitlab.com/yournook/nook",
            "https://github.com.example.com/yournook/nook",
            "https://example.com/github.com/nook",
            "https://github.com@example.com/yournook/nook",
            "https://github.com/yournook",
            "https://github.com/yournook/nook/pulls",
            "https://github.com/yournook/..",
            "https://github.com/yournook/nook?a=b",
            "/srv/git/github.com:yournook/nook",
            "../nook.git",
            "file:///srv/nook.git",
        ] {
            assert_eq!(parse_url(url), None, "{url}");
        }
    }

    #[test]
    fn a_url_is_shown_without_its_login() {
        let shown = without_logins("https://me:secret@gitlab.com/a/b.git");
        assert_eq!(shown, "https://gitlab.com/a/b.git");
        for other in ["/srv/a@b.git", "https://example.com/@me/b.git"] {
            assert_eq!(without_logins(other), other);
        }
    }

    #[test]
    fn a_branch_is_one_value_of_a_query() {
        assert_eq!(query_value("me:fix/a&b#1é"), "me%3Afix/a%26b%231%C3%A9");
    }

    #[test]
    fn the_reason_of_a_refused_push_comes_first_and_without_hints() {
        let stdout =
            "To github.com:a/b.git\n!\tc0de:refs/heads/nook/1\t[rejected] (fetch first)\nDone\n";
        let stderr = "error: failed to push some refs to 'github.com:a/b.git'\nhint: Updates\n";
        assert_eq!(push_failure(stdout, stderr), "[rejected] (fetch first)");
        let stderr = "remote: GH006: Protected branch\nerror: failed to push some refs to 'x'\n";
        let stdout = "!\tc:refs/heads/a\t[remote rejected] (protected branch hook declined)\n";
        assert_eq!(
            push_failure(stdout, stderr),
            "[remote rejected] (protected branch hook declined) remote: GH006: Protected branch"
        );
    }

    #[test]
    fn the_reason_of_a_refused_push_has_no_login() {
        let stdout = "To https://secret@github.com/a/b\n!\tc:refs/heads/a\t[rejected]\n";
        let stderr = "fatal: could not read Password for 'https://secret@github.com': terminal \
                      prompts disabled\nsee https://me:secret@github.com/a/b and me@example.com\n";
        assert_eq!(
            push_failure(stdout, stderr),
            "[rejected] fatal: could not read Password for 'https://github.com': terminal prompts \
             disabled see https://github.com/a/b and me@example.com"
        );
    }

    #[test]
    fn the_reason_of_a_failed_fetch_has_no_login() {
        let dir = TempHome::new();
        let repo = TestRepo::init(dir.path().join("repo"));
        repo.git(&["remote", "add", "origin", "ssh://git@github.com/a/b.git"]);
        let says = "echo \"no Password for 'https://secret@github.com'\" >&2; false";
        repo.git(&["config", "core.sshCommand", says]);
        let path = std::env::var_os("PATH").unwrap();
        let environment = Environment::from_iter([("PATH", path)]);
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        let repo = repo.path().to_owned();
        let work = move || fetch(&repo, &environment, &"c0".repeat(20));

        let fetched = runtime.block_on(async { spawn_blocking(work).await });

        let error = fetched.unwrap().unwrap_err();
        let error = error.to_string();
        assert!(
            error.contains("no Password for 'https://github.com'"),
            "{error}"
        );
    }

    #[test]
    fn only_what_the_user_added_to_an_issue_is_repeated() {
        let issue = Issue {
            number: 52,
            url: "https://github.com/yournook/app/issues/52".to_owned(),
            title: "Limit the login".to_owned(),
            body: "Thanks @someone. Fixes #7.\n".to_owned(),
        };
        let text = issue.text();

        assert_eq!(added_to(&issue, &text), "");
        let added = format!("{text}\n\nKeep the old limit.\n");
        assert_eq!(added_to(&issue, &added), "Keep the old limit.");
        // The user changed the last word, so this is a text of their own.
        let changed = format!("{text}a");
        assert_eq!(added_to(&issue, &changed), changed);
        assert_eq!(added_to(&issue, " Do it. "), "Do it.");
    }

    const NO_GATES: &str =
        "Checked by Nook:\n\n- gates: none\n- approved: nothing needed a person\n";

    /// What `cut` adds to the text.
    const CUT: &str =
        "- cut: what was asked is too long for a pull request, so a part is missing\n";

    fn issue_52() -> Issue {
        Issue {
            number: 52,
            url: "https://github.com/yournook/app/issues/52".to_owned(),
            title: "Limit the login".to_owned(),
            body: "Thanks @someone.".to_owned(),
        }
    }

    /// Run `run`, for which a person wrote `prompt`.
    fn asked(run: u32, prompt: &str) -> AgentReport {
        AgentReport {
            run,
            agent: Some("fake".to_owned()),
            prompt: Some(prompt.to_owned()),
            agent_prompt: Some(format!("/skill {prompt}\n\nWhat Nook adds.")),
            fix: Vec::new(),
            last_message: None,
            note: None,
            issue: None,
        }
    }

    fn fixed(run: u32) -> AgentReport {
        AgentReport {
            fix: vec![Fault::Closed],
            ..asked(run, "Written by Nook, with a secret of a log")
        }
    }

    /// The text for a task that had `runs` runs, of which the agent had `agent_runs`.
    fn body(runs: u32, agent_runs: Vec<AgentReport>, issue: Option<Issue>) -> String {
        body_for(&described(runs, agent_runs, issue))
    }

    fn described(runs: u32, agent_runs: Vec<AgentReport>, issue: Option<Issue>) -> TaskDetails {
        TaskDetails {
            task: TaskReport {
                id: TaskId::new(7).unwrap(),
                branch: "nook/7".to_owned(),
                state: TaskState::Passed,
                reason: String::new(),
                waiting_check: None,
                activity: None,
            },
            worktree: PathBuf::new(),
            agent: None,
            interactive: false,
            prompt: None,
            issue,
            scope: Vec::new(),
            agent_prompt: None,
            agent_runs,
            commit: None,
            runs,
            back_in_run: None,
            checks: Vec::new(),
            unfinished_checks: Vec::new(),
            limits: Vec::new(),
            risk: None,
            signals: Vec::new(),
            decision: None,
            diff: None,
            pull_request: None,
            pull_request_status: None,
            pull_request_unreachable: None,
            push_failed: None,
            logs: Vec::new(),
        }
    }

    #[test]
    fn the_gates_are_those_of_the_last_run_or_of_the_one_that_the_state_is_from() {
        let check = |run, name: &str| CheckReport {
            step: String::new(),
            run,
            result: CheckResult {
                name: name.to_owned(),
                on_fail: OnFail::Fail,
                outcome: CheckOutcome::Passed,
                exit_code: Some(0),
                duration: Duration::ZERO,
                timeout: None,
                taken_from: None,
                commit: "c0ffee".to_owned(),
                config_commit: "c0f1".to_owned(),
                env_hash: "e1".to_owned(),
            },
        };
        let mut details = TaskDetails {
            checks: vec![check(1, "first"), check(2, "second")],
            commit: Some("c0ffee".to_owned()),
            ..described(2, Vec::new(), None)
        };
        assert!(body_for(&details).contains("- gates: ✓ second\n"));

        // Nothing happened in the conversation that was run 3.
        details.runs = 3;
        details.back_in_run = Some(2);
        assert!(body_for(&details).contains("- gates: ✓ second\n"));

        // Something was written in it, but nothing changed.
        details.back_in_run = None;
        assert!(body_for(&details).contains("- gates: ✓ second\n"));

        // Run 3 changed something, and there was no gate anymore.
        details.commit = Some("f00d".to_owned());
        assert!(body_for(&details).contains("- gates: none\n"));
    }

    fn block(heading: &str, text: &str) -> String {
        format!("\n<details>\n<summary>{heading}</summary>\n\n{text}\n\n</details>\n")
    }

    #[test]
    fn one_run_and_a_recheck_have_the_one_prompt() {
        let prompt = block("Prompt", "Do it.");
        let once = body(1, vec![asked(1, " Do it.\n")], None);
        assert_eq!(once, format!("{NO_GATES}{prompt}"));
        let rechecked = body(2, vec![asked(1, "Do it.")], None);
        assert_eq!(rechecked, format!("{NO_GATES}- runs: 2\n{prompt}"));
        assert_eq!(body(1, vec![asked(1, " ")], None), NO_GATES);
        assert_eq!(body(1, Vec::new(), None), NO_GATES);
    }

    #[test]
    fn the_same_prompt_is_there_once_with_the_runs_that_had_it() {
        let again = |runs: &[u32]| {
            let reports = runs.iter().map(|&run| asked(run, "Do it.")).collect();
            body(4, reports, None)
        };
        for (runs, heading) in [
            (&[1, 2][..], "Prompt of runs 1 and 2"),
            (&[1, 2, 4], "Prompt of runs 1, 2 and 4"),
        ] {
            let prompt = block(heading, "Do it.");
            assert_eq!(again(runs), format!("{NO_GATES}- runs: 4\n{prompt}"));
        }
    }

    #[test]
    fn another_prompt_comes_before_the_first_one_and_cannot_hide_it() {
        let runs = vec![
            asked(1, "Do it."),
            asked(2, "Not this."),
            asked(3, "Add a test:\n\n```\nleft open"),
        ];
        let last = block("Prompt of run 3", "> Add a test:\n>\n> ```\n> left open");
        let first = block("Prompt of run 1", "> Do it.");
        assert_eq!(
            body(3, runs, None),
            format!("{NO_GATES}- runs: 3\n{last}{first}")
        );
    }

    #[test]
    fn the_prompt_of_a_fix_is_left_out_and_the_text_says_so() {
        let fix =
            |fixes: &str| format!("with a prompt that Nook wrote to fix something in {fixes}\n");
        let once = body(2, vec![asked(1, "Do it."), fixed(2)], None);
        let prompt = block("Prompt of run 1", "Do it.");
        let says = fix("run 2");
        assert_eq!(once, format!("{NO_GATES}- runs: 2, {says}{prompt}"));

        let runs = vec![asked(1, "Do it."), fixed(2), asked(3, "More."), fixed(4)];
        let last = block("Prompt of run 3", "> More.");
        let first = block("Prompt of run 1", "> Do it.");
        let says = fix("runs 2 and 4");
        assert_eq!(
            body(4, runs, None),
            format!("{NO_GATES}- runs: 4, {says}{last}{first}")
        );
    }

    #[test]
    fn what_was_added_to_an_issue_stays_at_the_top_and_another_prompt_is_below() {
        let text = issue_52().text();
        let of = |prompts: &[&str]| {
            let runs = prompts.iter().zip(1..);
            let runs: Vec<_> = runs
                .map(|(added, run)| asked(run, &format!("{text}{added}")))
                .collect();
            body(u32::try_from(runs.len()).unwrap(), runs, Some(issue_52()))
        };
        let short = format!("Closes #52.\n\nKeep it short.\n\n{NO_GATES}");
        assert_eq!(of(&[""]), format!("Closes #52.\n\n{NO_GATES}"));
        assert_eq!(of(&["\n\nKeep it short."]), short);
        assert_eq!(
            of(&["\n\nKeep it short.", " Keep it short."]),
            format!("{short}- runs: 2\n")
        );
        assert_eq!(
            of(&["\n\nKeep it short.", "\n\nAdd a test."]),
            format!(
                "{short}- runs: 2\n{}",
                block("Prompt of run 2", "Add a test.")
            )
        );
        assert_eq!(
            of(&["\n\nKeep it short.", ""]),
            format!(
                "{short}- runs: 2\n{}",
                block("Prompt of run 2", "Only the text of the issue.")
            )
        );
    }

    #[test]
    fn a_text_that_github_would_refuse_is_cut_and_says_so() {
        let around = format!("{NO_GATES}{}", block("Prompt", "")).chars().count();
        let longest = "é".repeat(65_536 - around);
        let whole = body(1, vec![asked(1, &longest)], None);
        assert_eq!(whole, format!("{NO_GATES}{}", block("Prompt", &longest)));
        assert_eq!(whole.chars().count(), 65_536);

        let cut = body(1, vec![asked(1, &format!("{longest}é"))], None);
        let kept = "é".repeat(65_536 - around - CUT.len());
        assert_eq!(cut, format!("{NO_GATES}{CUT}{}", block("Prompt", &kept)));
        assert_eq!(cut.chars().count(), 65_536);
    }

    #[test]
    fn the_first_prompt_is_cut_before_the_last_one() {
        let checked = format!("{NO_GATES}- runs: 2\n{CUT}");
        let runs = |first: usize, last: usize| {
            let runs = vec![asked(1, &"a".repeat(first)), asked(2, &"b".repeat(last))];
            body(2, runs, None)
        };

        let some = runs(40_000, 40_000);
        assert_eq!(some.len(), 65_536);
        let last = block("Prompt of run 2", &format!("> {}", "b".repeat(40_000)));
        let start = format!("{checked}{last}");
        assert!(some.starts_with(&start));
        assert!(some[start.len()..].contains("Prompt of run 1"));

        let none = runs(40_000, 70_000);
        assert_eq!(none.len(), 65_536);
        assert!(none.starts_with(&checked));
        assert!(!none.contains("Prompt of run 1"));
        assert!(none.ends_with("b\n\n</details>\n"));
    }
}
