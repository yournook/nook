use nook_client::text::one_line;
use nook_protocol::event::PullRequest;
use nook_protocol::issue::Issue;
use nook_protocol::pull_request::{
    Comment, Mergeability, MergedBy, Merger, Problem, PullRequestCheck, PullRequestCheckOutcome,
    PullRequestState, PullRequestStatus, Readiness, ReviewVerdict, reviews_said,
};
use nook_words::say;

use super::heading;
use super::item::{Item, ItemId, Show, Tone};
use super::{Section, section};
use crate::doc::LineKind;
use crate::reader::Results;
use crate::text::sentence;
use crate::text::width;

pub(super) fn short(problem: &Problem<'_>) -> &'static str {
    match problem {
        Problem::Closed => say!("closed", as "a pull request"),
        Problem::Merged => say!("merged", as "a pull request"),
        Problem::Conflict(_) => say!("conflict"),
        Problem::ChangesRequested(_) => say!("changes requested"),
        Problem::ChecksFailed(_) => say!("check failed"),
        Problem::TakenOutOfQueue(_) => say!("taken out of the merge queue"),
    }
}

pub(super) fn pull_request(results: &Results, open: &PullRequest) -> Section {
    let details = &results.details;
    let problems = details.pull_request_problems();
    let heading = heading(say!("Pull request"), problems.first().map(short));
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
    lines.push(quiet(say!(
        "Pushed  {commit}",
        commit = one_line(&open.commit)
    )));
    let item = Item {
        title: say!("Pull request #{number}", number = open.number),
        unreachable: details.pull_request_unreachable.clone(),
        is_pull_request: true,
        ..Item::new(ItemId::PullRequest, name, Show::Styled(lines))
    };
    section(&heading, Tone::Busy, vec![item])
}

pub(crate) struct KnownPullRequest<'a> {
    pub(crate) open: &'a PullRequest,
    pub(crate) status: Option<&'a PullRequestStatus>,
    pub(crate) problems: Vec<Problem<'a>>,
    pub(crate) readiness: Readiness<'a>,
    /// What the user has to know about commits that Nook did not push.
    pub(crate) other_commits: Option<&'static str>,
    pub(crate) issue: Option<&'a Issue>,
    pub(crate) branch: &'a str,
    /// How many commits the task has, or 0 if that is not known.
    pub(crate) commits: usize,
}

/// Much of it is from GitHub, and so from anyone who can write to the pull request. Every line is
/// one line, and is escaped when it is drawn.
pub(crate) fn pull_request_text(known: &KnownPullRequest<'_>) -> Vec<(LineKind, String)> {
    use LineKind::{Plain, Quiet};
    let blank = || (Plain, String::new());
    let mut lines = vec![(Plain, one_line(&known.open.title))];
    let closes = known.issue.map(|issue| {
        let text = say!("Closes issue #{number}", number = issue.number);
        (Plain, text)
    });
    if let Some(status) = known.status {
        lines.push(state_line(known, status));
        lines.extend(closes);
        lines.push(blank());
        let merger = match &known.readiness {
            Readiness::Open(open) => open.merger.as_ref(),
            _ => None,
        };
        lines.extend(review_lines(status, known.other_commits, merger));
        for comment in &status.comments {
            lines.push(blank());
            lines.extend(comment_lines(comment));
        }
        if status.has_more {
            lines.push(blank());
            let more = say!("GitHub has more checks, reviews, or comments than are shown here.");
            lines.push((Quiet, more.to_owned()));
        }
    } else {
        lines.extend(closes);
        lines.push(blank());
        lines.push((Quiet, say!("GitHub was not asked yet").to_owned()));
    }
    lines
}

fn state_line(known: &KnownPullRequest<'_>, status: &PullRequestStatus) -> (LineKind, String) {
    let problems = &known.problems;
    let what = match (problems.first(), status.state, &known.readiness) {
        (Some(problem), _, _) => short(problem).to_owned(),
        (None, PullRequestState::Merged, _) => say!("merged", as "a pull request").to_owned(),
        (None, PullRequestState::Closed, _) => say!("closed", as "a pull request").to_owned(),
        (None, PullRequestState::Open, Readiness::Open(how)) => how.to_string(),
        (None, PullRequestState::Open, _) if status.is_in_merge_queue() => {
            say!("in the merge queue").to_owned()
        }
        (None, PullRequestState::Open, _) => say!("open", as "a pull request").to_owned(),
    };
    let (branch, base) = (known.branch, &status.base);
    let text = if known.commits > 0 {
        say!(
            one "{what}, {branch} into {base}, {count} commit",
            many "{what}, {branch} into {base}, {count} commits",
            count = known.commits,
            what,
            branch,
            base
        )
    } else {
        say!("{what}, {branch} into {base}", what, branch, base)
    };
    let kind = if problems.is_empty() {
        LineKind::Plain
    } else {
        LineKind::Waits
    };
    (kind, sentence(&one_line(&text)))
}

fn review_lines(
    status: &PullRequestStatus,
    other_commits: Option<&str>,
    merger: Option<&Merger>,
) -> Vec<(LineKind, String)> {
    use LineKind::{Failure, Plain, Quiet, Waits};
    let names = [
        say!("Other commits"),
        say!("Checks on GitHub"),
        say!("Review"),
        say!("Merge"),
    ];
    let widest = names.into_iter().map(width).max().unwrap_or(0);
    let row = |name: &str, text: &str| {
        let space = " ".repeat(widest + 2 - width(name));
        format!("{name}{space}{text}")
    };
    let [other_name, checks_name, review_name, merge_name] = names;
    let checks: Vec<String> = status.checks.iter().map(check_text).collect();
    let checks = if checks.is_empty() {
        say!("None").to_owned()
    } else {
        checks.join("  ")
    };
    let failed = |check: &&PullRequestCheck| check.outcome == PullRequestCheckOutcome::Failed;
    let has_failed = status.checks.iter().any(|check| failed(&check));
    let other = other_commits.map(|said| (Plain, row(other_name, &sentence(said))));
    let mut lines: Vec<_> = other.into_iter().collect();
    lines.push((
        if has_failed { Failure } else { Plain },
        row(checks_name, &checks),
    ));
    for check in status.checks.iter().filter(failed) {
        if let Some(log) = &check.log {
            let name = one_line(&check.name);
            lines.push((
                Quiet,
                format!("  {}  {}", say!("Log of {name}", name), log.display()),
            ));
        }
    }
    let (review, is_waiting) = review_text(status);
    lines.push((
        if is_waiting { Waits } else { Plain },
        row(review_name, &review),
    ));
    if let Some(merger) = merger {
        let kind = if merger.by == MergedBy::Person {
            Waits
        } else {
            Plain
        };
        let who = sentence(&one_line(&merger.to_string()));
        lines.push((kind, row(merge_name, &who)));
    }
    if let Mergeability::Conflict(conflict) = &status.mergeability {
        let base = one_line(&status.base.to_string());
        match conflict.files.as_deref() {
            Some(files) if !files.is_empty() => {
                lines.push((Waits, say!("Conflicts with {base} in", base)));
                let file = |file: &String| (Plain, format!("  {}", one_line(file)));
                lines.extend(files.iter().map(file));
            }
            _ => {
                let text = say!(
                    "Conflicts with {base}, but nook could not find the files",
                    base
                );
                lines.push((Waits, text));
            }
        }
    }
    lines
}

fn check_text(check: &PullRequestCheck) -> String {
    let name = one_line(&check.name);
    match check.outcome {
        PullRequestCheckOutcome::Passed => format!("✓ {name}"),
        PullRequestCheckOutcome::Failed => format!("✗ {name}"),
        PullRequestCheckOutcome::Running => format!("▸ {name}"),
    }
}

/// Also returns whether a request for changes waits for an answer.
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
