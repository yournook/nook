//! The pull request of a task, as GitHub has it.

use nook_client::text::one_line;
use nook_protocol::event::PullRequest;
use nook_protocol::issue::Issue;
use nook_protocol::pull_request::{
    Comment, Mergeability, Problem, PullRequestCheck, PullRequestCheckOutcome, PullRequestState,
    PullRequestStatus, Readiness, ReviewVerdict, reviews_said,
};

use super::item::{Item, ItemId, Show, Tone};
use super::{Section, section};
use crate::doc::LineKind;
use crate::reader::Results;
use crate::text::sentence;

/// A problem of a pull request in a few words.
pub(super) fn short(problem: &Problem<'_>) -> &'static str {
    match problem {
        Problem::Closed => "closed",
        Problem::Merged => "merged",
        Problem::Conflict(_) => "conflict",
        Problem::ChangesRequested(_) => "changes requested",
        Problem::ChecksFailed(_) => "check failed",
        Problem::TakenOutOfQueue(_) => "taken out of the merge queue",
    }
}

pub(super) fn pull_request(results: &Results, open: &PullRequest) -> Section {
    let details = &results.details;
    let problems = details.pull_request_problems();
    let heading = match problems.first() {
        Some(problem) => format!("Pull request  {}", short(problem)),
        None => "Pull request".to_owned(),
    };
    let name = format!("#{} {}", open.number, open.title);
    let mut lines = pull_request_text(&KnownPullRequest {
        open,
        status: details.pull_request_status.as_ref(),
        problems,
        readiness: details.pull_request_readiness(),
        other_commits: details.about_other_commits(),
        issue: details.issue.as_ref(),
        branch: &details.task.branch,
        commits: results.commits.as_ref().map_or(0, Vec::len),
    });
    let quiet = |text| (LineKind::Quiet, text);
    lines.push(quiet(String::new()));
    lines.push(quiet(one_line(&open.url)));
    lines.push(quiet(format!("Pushed  {}", one_line(&open.commit))));
    let item = Item {
        title: format!("Pull request #{}", open.number),
        unreachable: details.pull_request_unreachable.clone(),
        is_pull_request: true,
        ..Item::new(ItemId::PullRequest, name, Show::Styled(lines))
    };
    section(&heading, Tone::Busy, vec![item])
}

/// What is known about the pull request of a task, for its text.
pub(crate) struct KnownPullRequest<'a> {
    pub(crate) open: &'a PullRequest,
    /// What GitHub said last, if it was asked.
    pub(crate) status: Option<&'a PullRequestStatus>,
    pub(crate) problems: Vec<Problem<'a>>,
    pub(crate) readiness: Readiness<'a>,
    /// What the user has to know about commits that Nook did not push.
    pub(crate) other_commits: Option<&'static str>,
    /// The issue that it closes.
    pub(crate) issue: Option<&'a Issue>,
    pub(crate) branch: &'a str,
    /// How many commits the task has, or 0 if that is not known.
    pub(crate) commits: usize,
}

/// What the text of a pull request says. Much of it is from GitHub, and so from anyone
/// who can write to the pull request. Every line is one line, and is escaped when it is
/// drawn.
pub(crate) fn pull_request_text(known: &KnownPullRequest<'_>) -> Vec<(LineKind, String)> {
    use LineKind::{Plain, Quiet};
    let blank = || (Plain, String::new());
    let mut lines = vec![(Plain, one_line(&known.open.title))];
    let closes = known.issue.map(|issue| {
        let text = format!("Closes issue #{}", issue.number);
        (Plain, text)
    });
    if let Some(status) = known.status {
        lines.push(state_line(known, status));
        lines.extend(closes);
        lines.push(blank());
        lines.extend(review_lines(status, known.other_commits));
        for comment in &status.comments {
            lines.push(blank());
            lines.extend(comment_lines(comment));
        }
        if status.has_more {
            lines.push(blank());
            let more = "GitHub has more checks, reviews, or comments than are shown here.";
            lines.push((Quiet, more.to_owned()));
        }
    } else {
        lines.extend(closes);
        lines.push(blank());
        lines.push((Quiet, "GitHub was not asked yet".to_owned()));
    }
    lines
}

/// How the pull request stands, and where it goes.
fn state_line(known: &KnownPullRequest<'_>, status: &PullRequestStatus) -> (LineKind, String) {
    let problems = &known.problems;
    let what = match (problems.first(), status.state, &known.readiness) {
        (Some(problem), _, _) => short(problem).to_owned(),
        (None, PullRequestState::Merged, _) => "merged".to_owned(),
        (None, PullRequestState::Closed, _) => "closed".to_owned(),
        (None, PullRequestState::Open, Readiness::Open(how)) => how.to_string(),
        (None, PullRequestState::Open, _) if status.is_in_merge_queue() => {
            "in the merge queue".to_owned()
        }
        (None, PullRequestState::Open, _) => "open".to_owned(),
    };
    let mut text = format!("{what}, {} into {}", known.branch, status.base);
    if known.commits > 0 {
        let plural = if known.commits == 1 { "" } else { "s" };
        text = format!("{text}, {} commit{plural}", known.commits);
    }
    let kind = if problems.is_empty() {
        LineKind::Plain
    } else {
        LineKind::Waits
    };
    (kind, sentence(&one_line(&text)))
}

/// What is said about `other_commits`, then the checks, the review, and the conflict of a
/// pull request.
fn review_lines(
    status: &PullRequestStatus,
    other_commits: Option<&str>,
) -> Vec<(LineKind, String)> {
    use LineKind::{Failure, Plain, Quiet, Waits};
    // The names are in a column of their own.
    let row = |name: &str, text: &str| format!("{name:<18}{text}");
    let checks: Vec<String> = status.checks.iter().map(check_text).collect();
    let checks = if checks.is_empty() {
        "None".to_owned()
    } else {
        checks.join("  ")
    };
    let failed = |check: &&PullRequestCheck| check.outcome == PullRequestCheckOutcome::Failed;
    let has_failed = status.checks.iter().any(|check| failed(&check));
    let other = other_commits.map(|said| (Plain, row("Other commits", &sentence(said))));
    let mut lines: Vec<_> = other.into_iter().collect();
    lines.push((
        if has_failed { Failure } else { Plain },
        row("Checks on GitHub", &checks),
    ));
    for check in status.checks.iter().filter(failed) {
        if let Some(log) = &check.log {
            let name = one_line(&check.name);
            lines.push((Quiet, format!("  Log of {name}  {}", log.display())));
        }
    }
    let (review, is_waiting) = review_text(status);
    lines.push((
        if is_waiting { Waits } else { Plain },
        row("Review", &review),
    ));
    if let Mergeability::Conflict(conflict) = &status.mergeability {
        let base = one_line(&status.base.to_string());
        match conflict.files.as_deref() {
            Some(files) if !files.is_empty() => {
                lines.push((Waits, format!("Conflicts with {base} in")));
                let file = |file: &String| (Plain, format!("  {}", one_line(file)));
                lines.extend(files.iter().map(file));
            }
            _ => {
                let text = format!("Conflicts with {base}, but nook could not find the files");
                lines.push((Waits, text));
            }
        }
    }
    lines
}

/// A check with its mark.
fn check_text(check: &PullRequestCheck) -> String {
    let name = one_line(&check.name);
    match check.outcome {
        PullRequestCheckOutcome::Passed => format!("✓ {name}"),
        PullRequestCheckOutcome::Failed => format!("✗ {name}"),
        PullRequestCheckOutcome::Running => format!("▸ {name}"),
    }
}

/// What the reviews say, and whether a request for changes waits for an answer.
fn review_text(status: &PullRequestStatus) -> (String, bool) {
    let is_waiting = status
        .reviews
        .iter()
        .any(|review| review.verdict == ReviewVerdict::ChangesRequested && !review.is_answered);
    (
        sentence(&one_line(&reviews_said(&status.reviews))),
        is_waiting,
    )
}

/// A comment: who wrote it, where, and its text indented.
fn comment_lines(comment: &Comment) -> Vec<(LineKind, String)> {
    let mut who = one_line(&comment.author);
    if let Some(path) = &comment.path {
        who = format!("{who}  {}", one_line(path));
        if let Some(line) = comment.line {
            who = format!("{who}:{line}");
        }
    }
    let mut lines = vec![(LineKind::Author, who)];
    for line in comment.body.lines() {
        let indented = if line.is_empty() {
            String::new()
        } else {
            format!("  {line}")
        };
        lines.push((LineKind::Plain, indented));
    }
    lines
}

#[cfg(test)]
mod tests;
