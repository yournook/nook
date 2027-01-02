//! What GitHub says about a pull request. Much of it is from anyone who can write there.

use nook_protocol::event::PullRequest;
use nook_protocol::pull_request::{
    Comment, Mergeability, Problem, PullRequestCheckOutcome, PullRequestState, PullRequestStatus,
    Readiness, reviews_said,
};
use nook_protocol::status::TaskDetails;
use nook_protocol::task::TaskState;
use nook_words::{list, say};

use crate::clean::{one_line, sentence};

pub(super) fn short(problem: &Problem<'_>) -> &'static str {
    match problem {
        Problem::Closed => say!("closed"),
        Problem::Merged => TaskState::Merged.words(),
        Problem::Conflict(_) => say!("conflict"),
        Problem::ChangesRequested(_) => say!("changes requested"),
        Problem::ChecksFailed(_) => say!("check failed"),
        Problem::TakenOutOfQueue(_) => say!("taken out of the merge queue"),
    }
}

pub(super) fn text(details: &TaskDetails, open: &PullRequest, commits: usize) -> String {
    let mut lines = vec![one_line(&open.title)];
    let closes = details.issue.as_ref();
    let closes = closes.map(|issue| say!("Closes issue #{number}", number = issue.number));
    if let Some(status) = &details.pull_request_status {
        lines.push(state(details, status, commits));
        lines.extend(closes);
        lines.push(String::new());
        if let Some(others) = details.about_other_commits() {
            lines.push(sentence(others));
        }
        lines.extend(checks(status));
        if let Readiness::Open(open) = details.pull_request_readiness()
            && let Some(merger) = &open.merger
        {
            let who = sentence(&one_line(&merger.to_string()));
            lines.push(say!("Merge: {who}", who));
        }
        for comment in &status.comments {
            lines.push(String::new());
            lines.extend(said(comment));
        }
        if status.has_more {
            let more = say!("GitHub has more checks, reviews, or comments than are shown here.");
            lines.extend([String::new(), more.to_owned()]);
        }
    } else {
        lines.extend(closes);
        lines.extend([String::new(), say!("GitHub was not asked yet").to_owned()]);
    }
    lines.extend([
        String::new(),
        one_line(&open.url),
        say!("Pushed {commit}", commit = one_line(&open.commit)),
    ]);
    lines.join("\n")
}

fn state(details: &TaskDetails, status: &PullRequestStatus, commits: usize) -> String {
    let problems = details.pull_request_problems();
    let what = match (
        problems.first(),
        status.state,
        details.pull_request_readiness(),
    ) {
        (Some(problem), _, _) => short(problem).to_owned(),
        (None, PullRequestState::Merged, _) => TaskState::Merged.words().to_owned(),
        (None, PullRequestState::Closed, _) => say!("closed").to_owned(),
        (None, PullRequestState::Open, Readiness::Open(how)) => how.to_string(),
        (None, PullRequestState::Open, _) if status.is_in_merge_queue() => {
            say!("in the merge queue").to_owned()
        }
        (None, PullRequestState::Open, _) => say!("open").to_owned(),
    };
    let (branch, base) = (&details.task.branch, &status.base);
    let count =
        (commits > 0).then(|| say!(one "{count} commit", many "{count} commits", count = commits));
    let parts = [what, say!("{branch} into {base}", branch, base)];
    sentence(&one_line(&list(parts.into_iter().chain(count))))
}

fn checks(status: &PullRequestStatus) -> Vec<String> {
    let mut lines = vec![say!("Checks on GitHub").to_owned()];
    lines.extend(status.checks.iter().map(|check| {
        let mark = match check.outcome {
            PullRequestCheckOutcome::Passed => "✓",
            PullRequestCheckOutcome::Failed => "✗",
            PullRequestCheckOutcome::Running => "▸",
        };
        format!("  {mark} {}", one_line(&check.name))
    }));
    if status.checks.is_empty() {
        lines.push(format!("  {}", say!("None")));
    }
    let reviews = sentence(&one_line(&reviews_said(&status.reviews)));
    lines.push(say!("Review: {reviews}", reviews));
    if let Mergeability::Conflict(conflict) = &status.mergeability {
        let base = one_line(&status.base.to_string());
        match conflict.files.as_deref() {
            Some(files) if !files.is_empty() => {
                lines.push(say!("Conflicts with {base} in", base));
                lines.extend(files.iter().map(|file| format!("  {}", one_line(file))));
            }
            _ => lines.push(say!(
                "Conflicts with {base}, but nook could not find the files",
                base
            )),
        }
    }
    lines
}

pub(crate) fn said(comment: &Comment) -> Vec<String> {
    let place = match (&comment.path, comment.line) {
        (Some(path), Some(line)) => format!("  {}:{line}", one_line(path)),
        (Some(path), None) => format!("  {}", one_line(path)),
        (None, _) => String::new(),
    };
    let who = format!("{}{place}", one_line(&comment.author));
    let body = comment.body.lines().map(|line| format!("  {line}"));
    std::iter::once(who).chain(body).collect()
}
