//! What a person wrote is in the color of text, and what Nook says or added is dim and named in
//! words.

mod parts;

use nook_client::text::one_line;
use nook_protocol::issue::Issue;
use nook_protocol::note::FORM;
use nook_protocol::status::{AgentReport, TaskDetails};
use nook_words::say;

use crate::doc::LineKind;
use crate::text::{fit, width};

/// In cells, at 80 columns. Only five rows are in view in 80x24, so what is above the prompt of the
/// last run takes one row each.
const ROW: usize = 72;

type Line = (LineKind, String);

#[derive(Debug, PartialEq, Eq)]
enum Added<'a> {
    Nothing,
    Around { before: &'a str, after: &'a str },
    Unclear(&'a str),
}

impl<'a> Added<'a> {
    fn to(run: &'a AgentReport) -> Self {
        let Some(whole) = run.agent_prompt.as_deref() else {
            return Self::Nothing;
        };
        // The blanks at the end are lost when Nook puts the prompt into a longer text.
        let prompt = run.prompt.as_deref().unwrap_or_default().trim_end();
        // Nook always writes the same at the end, where the prompt is not.
        let asked = whole.strip_suffix(FORM).unwrap_or(whole);
        let at = asked.find(prompt).filter(|_| !prompt.is_empty());
        // A short prompt can also be in what else Nook wrote.
        let Some(at) = at.filter(|&at| asked.rfind(prompt) == Some(at)) else {
            return Self::Unclear(whole);
        };
        let before = whole[..at].trim();
        let after = whole[at + prompt.len()..].trim();
        if before.is_empty() && after.is_empty() {
            Self::Nothing
        } else {
            Self::Around { before, after }
        }
    }

    /// What Nook wrote before the prompt needs no words if it `is_in_view` anyway. In a run that
    /// `resumes`, all that Nook adds is what the agent did not know yet.
    fn summary(&self, is_in_view: bool, resumes: bool) -> Option<&'static str> {
        let more = Some(say!("nook told it more"));
        let (before, after) = match *self {
            Self::Nothing => return None,
            Self::Unclear(_) if resumes => return more,
            Self::Unclear(_) => return Some(say!("The agent got another text than the prompt")),
            Self::Around { before, after } => (before, after),
        };
        match (!before.is_empty() && !is_in_view, !after.is_empty()) {
            (false, false) => None,
            _ if resumes => more,
            (true, false) => Some(say!("nook added text before the prompt")),
            (false, true) => Some(say!("nook added text after the prompt")),
            (true, true) => Some(say!("nook added text before and after the prompt")),
        }
    }

    /// For the last run it is one row, so that the start of the prompt stays in view.
    fn above(&self, is_last: bool, resumes: bool) -> Vec<Line> {
        let Self::Around { before, .. } = *self else {
            return Vec::new();
        };
        if is_last && resumes && !before.is_empty() {
            return vec![quiet(say!(
                "Before this, nook told it how the task stands."
            ))];
        }
        let lines = added_lines(say!("nook added before the prompt:"), before);
        if !is_last || lines.len() < 2 {
            return lines;
        }
        let words: Vec<&str> = before.split_whitespace().collect();
        // The item of the list with that name has all of it.
        let heading = say!("nook added before the prompt, see the whole text:");
        let row = format!("{heading} {}", words.join(" "));
        vec![quiet(fit(&row, ROW))]
    }

    fn below(&self) -> Vec<Line> {
        let added = match *self {
            Self::Nothing => Vec::new(),
            Self::Around { after, .. } => added_lines(say!("nook added after the prompt:"), after),
            Self::Unclear(whole) => {
                let mut lines = vec![quiet(say!("The whole text that the agent got:"))];
                lines.extend(all_lines(LineKind::Plain, whole));
                lines
            }
        };
        let apart = (!added.is_empty()).then(blank);
        apart.into_iter().chain(added).collect()
    }
}

fn added_lines(heading: &str, text: &str) -> Vec<Line> {
    if text.is_empty() {
        return Vec::new();
    }

    let row = format!("{heading} {text}");
    if !text.contains('\n') && width(&one_line(&row)) <= ROW {
        return vec![quiet(row)];
    }
    let mut lines = vec![quiet(heading)];
    lines.extend(all_lines(LineKind::Quiet, text));
    lines
}

fn blank() -> Line {
    (LineKind::Plain, String::new())
}

fn quiet(text: impl Into<String>) -> Line {
    (LineKind::Quiet, text.into())
}

pub(crate) fn all_lines(kind: LineKind, text: &str) -> impl Iterator<Item = Line> {
    let lines = text.trim_end().split('\n');
    lines.map(move |line| (kind, line.to_owned()))
}

fn fix_of(run: &AgentReport) -> Option<String> {
    let faults: Vec<String> = run.fix.iter().map(ToString::to_string).collect();
    (!faults.is_empty()).then(|| faults.join(", "))
}

/// The user can resume a task without a word.
pub(crate) fn name(details: &TaskDetails) -> String {
    let runs = &details.agent_runs;
    let added = parts::added_last(details);
    let waits = details.asked.last().is_some_and(|part| part.run.is_none());
    let fix = runs.last().and_then(fix_of).filter(|_| !waits);
    let own = || {
        let asked = || runs.iter().rev().find_map(AgentReport::asked);
        let prompt = added.or_else(asked).unwrap_or(say!("Not recorded"));
        let first = prompt.lines().map(str::trim).find(|line| !line.is_empty());
        first.unwrap_or(say!("Nothing")).to_owned()
    };
    fix.map_or_else(own, |faults| say!("Fix: {what}", what = faults))
}

pub(crate) fn whole(details: &TaskDetails) -> Option<&str> {
    let run = details.agent_runs.last()?;
    let more = Added::to(run) != Added::Nothing;
    run.agent_prompt.as_deref().filter(|_| more)
}

/// It fits into one [`ROW`]. An issue is between this row and what Nook added before the prompt.
fn top_row(runs: &[AgentReport], has_issue: bool) -> Option<String> {
    let last = runs.last();
    let added = last.and_then(|run| Added::to(run).summary(!has_issue, run.resumed));
    match (runs.len(), added) {
        (0 | 1, added) => added.map(|added| say!("{added}. See below.", added)),
        (count, None) => Some(say!(
            "Asked in {count} runs, the last one first. More below.",
            count
        )),
        (count, Some(added)) => Some(say!("{count} runs, last one first · {added}", count, added)),
    }
}

/// The last run comes first. The accounts are there if the caller `names_accounts`, or if one is
/// not the default.
pub(crate) fn lines(details: &TaskDetails, names_accounts: bool) -> Vec<Line> {
    let runs = &details.agent_runs;
    let issue = details.issue.as_ref();
    let names_accounts = names_accounts || runs.iter().any(|run| run.account.is_some());
    let several = runs.len() > 1 || names_accounts;
    let top = top_row(runs, issue.is_some());
    let mut lines: Vec<Line> = top.map(quiet).into_iter().collect();
    // The heading of a run and what Nook added before the prompt need no empty row above
    // them, which the prompt can use.
    let goes_on =
        |run: &AgentReport| several || !Added::to(run).above(true, run.resumed).is_empty();
    if !lines.is_empty() && (issue.is_some() || !runs.last().is_some_and(goes_on)) {
        lines.push(blank());
    }
    if let Some(issue) = issue {
        lines.extend(issue_lines(issue));
        lines.push(blank());
    }
    for (at, run) in runs.iter().enumerate().rev() {
        let is_last = at + 1 == runs.len();
        if !is_last {
            lines.push(blank());
        }
        if several {
            let is_only = runs.len() == 1;
            let number = run.run;
            let name = if is_last && !is_only {
                say!("Run {number}, the last one", number)
            } else {
                say!("Run {number}", number)
            };
            let resumed = if run.resumed {
                format!("  {}", say!("resumed"))
            } else {
                String::new()
            };
            let account = run.account_name().filter(|_| names_accounts);
            let account =
                account.map_or_default(|name| format!("  {}", say!("account {name}", name)));
            let heading = format!("{name}  {}{account}{resumed}", run.agent);
            lines.push((LineKind::File, heading));
        } else if issue.is_some() {
            lines.push((LineKind::File, say!("The prompt").to_owned()));
        }
        let added = Added::to(run);
        let above = added.above(is_last, run.resumed);
        let fix = fix_of(run).map(|faults| say!("nook wrote this prompt to fix: {faults}", faults));
        // The row about a fix is enough between the prompt and the one row above that.
        let is_apart = above.is_empty() || (is_last && fix.is_some());
        lines.extend(above);
        lines.extend((!is_apart).then(blank));
        // The prompt that Nook wrote names everything that is wrong, also what is cut here.
        lines.extend(fix.map(|fix| quiet(if is_last { fit(&fix, ROW) } else { fix })));
        let for_run = parts::added_for(&details.asked, run);
        if for_run.is_empty() || run.prompt.is_some() {
            lines.extend(prompt_lines(run, &runs[at + 1..], issue));
        }
        lines.extend(for_run);
        lines.extend(added.below());
        lines.extend(start_lines(run));
    }
    lines.extend(parts::in_order(&details.asked));
    let mut all = parts::for_the_next_run(&details.asked);
    all.extend(lines);
    all
}

fn start_lines(run: &AgentReport) -> Vec<Line> {
    if run.added.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![
        blank(),
        quiet(say!("nook added to the start of the agent:")),
    ];
    for added in run.added.describe() {
        lines.extend(all_lines(LineKind::Quiet, &added));
    }
    lines
}

fn issue_lines(issue: &Issue) -> Vec<Line> {
    let heading = format!("#{} {}", issue.number, issue.title);
    let rest = format!("{}\n\n{}", issue.url, issue.body);
    let mut lines = vec![(LineKind::Plain, heading)];
    lines.extend(all_lines(LineKind::Plain, &rest));
    lines
}

/// A text that is above already, as that of one of the `later` runs or of the `issue`, is only
/// named.
fn prompt_lines(run: &AgentReport, later: &[AgentReport], issue: Option<&Issue>) -> Vec<Line> {
    let prompt = run.prompt.as_deref().map(str::trim_end);
    let Some(prompt) = prompt.filter(|prompt| !prompt.is_empty()) else {
        return vec![quiet(if run.resumed {
            say!("It was resumed without a text from you.")
        } else {
            say!("No prompt was recorded.")
        })];
    };
    if issue.is_some_and(|issue| issue.text() == prompt) {
        return vec![quiet(say!("The text of the issue, as above."))];
    }
    if let Some(same) = later.iter().find(|later| later.prompt == run.prompt) {
        return vec![quiet(say!(
            "The same prompt as in run {number}.",
            number = same.run
        ))];
    }
    all_lines(LineKind::Plain, prompt).collect()
}

#[cfg(test)]
mod tests;
