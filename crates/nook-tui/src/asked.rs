//! What the agent of each run was asked, and what Nook added to that and to its start.
//!
//! What a person wrote is in the color of text, and what Nook says or added is dim and
//! named in words.

mod parts;

use nook_client::text::one_line;
use nook_core::issue::Issue;
use nook_core::note::FORM;
use nook_core::status::{AgentReport, TaskDetails};

use crate::doc::LineKind;
use crate::text::{fit, width};

/// The cells of a row of the text in 80 columns. Only five rows are in view in 80x24, so
/// what is above the prompt of the last run takes one row each.
const ROW: usize = 72;

type Line = (LineKind, String);

/// What the agent got besides the prompt of its run.
#[derive(Debug, PartialEq, Eq)]
enum Added<'a> {
    /// Nothing, or it is not known yet, because the agent has not started.
    Nothing,
    /// The prompt is in the text, with this before and after it.
    Around { before: &'a str, after: &'a str },
    /// It cannot be told which part of this text is the prompt.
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

    /// What is said in the first row, so that the user knows without scrolling. The text
    /// before the prompt needs no words there if it `is_in_view` anyway. In a run that `resumes`,
    /// all that Nook adds is what the agent did not know yet.
    fn summary(&self, is_in_view: bool, resumes: bool) -> Option<&'static str> {
        const MORE: Option<&str> = Some("Nook told it more");
        let (before, after) = match *self {
            Self::Nothing => return None,
            Self::Unclear(_) if resumes => return MORE,
            Self::Unclear(_) => return Some("The agent got another text than the prompt"),
            Self::Around { before, after } => (before, after),
        };
        match (!before.is_empty() && !is_in_view, !after.is_empty()) {
            (false, false) => None,
            _ if resumes => MORE,
            (true, false) => Some("Nook added text before the prompt"),
            (false, true) => Some("Nook added text after the prompt"),
            (true, true) => Some("Nook added text before and after the prompt"),
        }
    }

    /// What belongs above the prompt. For the last run it is one row, so that the start of
    /// the prompt stays in view.
    fn above(&self, is_last: bool, resumes: bool) -> Vec<Line> {
        let Self::Around { before, .. } = *self else {
            return Vec::new();
        };
        if is_last && resumes && !before.is_empty() {
            return vec![quiet("Before this, Nook told it how the task stands.")];
        }
        let lines = added_lines("before", before);
        if !is_last || lines.len() < 2 {
            return lines;
        }
        let words: Vec<&str> = before.split_whitespace().collect();
        // The item of the list with that name has all of it.
        let heading = "Nook added before the prompt, see the whole text:";
        let row = format!("{heading} {}", words.join(" "));
        vec![quiet(fit(&row, ROW))]
    }

    /// What belongs below the prompt.
    fn below(&self) -> Vec<Line> {
        let added = match *self {
            Self::Nothing => Vec::new(),
            Self::Around { after, .. } => added_lines("after", after),
            Self::Unclear(whole) => {
                let mut lines = vec![quiet("The whole text that the agent got:")];
                lines.extend(all_lines(LineKind::Plain, whole));
                lines
            }
        };
        let apart = (!added.is_empty()).then(blank);
        apart.into_iter().chain(added).collect()
    }
}

/// All of a `text` that Nook added, beside its heading if both fit into one row.
fn added_lines(place: &str, text: &str) -> Vec<Line> {
    if text.is_empty() {
        return Vec::new();
    }
    let heading = format!("Nook added {place} the prompt:");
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

/// What is wrong that the agent of `run` was to fix, or `None` if it was no fix.
fn fix_of(run: &AgentReport) -> Option<String> {
    let faults: Vec<String> = run.fix.iter().map(ToString::to_string).collect();
    (!faults.is_empty()).then(|| format!("fix: {}", faults.join(", ")))
}

/// What was asked last in the fewest words. The user can resume a task without a word.
pub(crate) fn name(details: &TaskDetails) -> String {
    let runs = &details.agent_runs;
    let added = parts::added_last(details);
    let waits = details.asked.last().is_some_and(|part| part.run.is_none());
    let fix = runs.last().and_then(fix_of).filter(|_| !waits);
    fix.unwrap_or_else(|| {
        let asked = || runs.iter().rev().find_map(AgentReport::asked);
        let prompt = added.or_else(asked).unwrap_or("not recorded");
        let first = prompt.lines().map(str::trim).find(|line| !line.is_empty());
        first.unwrap_or("nothing").to_owned()
    })
}

/// The whole text that the agent of the last run got, if it is more than the prompt.
pub(crate) fn whole(details: &TaskDetails) -> Option<&str> {
    let run = details.agent_runs.last()?;
    let more = Added::to(run) != Added::Nothing;
    run.agent_prompt.as_deref().filter(|_| more)
}

/// The row above everything else: that there are earlier runs, and that the agent of the
/// last one got more than the prompt. It fits into one [`ROW`]. An issue is between this
/// row and what Nook added before the prompt.
fn top_row(runs: &[AgentReport], has_issue: bool) -> Option<String> {
    let last = runs.last();
    let added = last.and_then(|run| Added::to(run).summary(!has_issue, run.resumed));
    match (runs.len(), added) {
        (0 | 1, added) => added.map(|added| format!("{added}. See below.")),
        (count, None) => Some(format!(
            "Asked in {count} runs, the last one first. More below."
        )),
        (count, Some(added)) => Some(format!("{count} runs, last one first · {added}")),
    }
}

/// The issue that the task is from, and what every run was asked, the last one first. The
/// account of each run is there if the caller `names_accounts`, or if one is not the default.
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
            let last = if is_last && !is_only {
                ", the last one"
            } else {
                ""
            };
            let resumed = if run.resumed { "  resumed" } else { "" };
            let account = run.account_name().filter(|_| names_accounts);
            let account = account.map_or_default(|name| format!("  account {name}"));
            let heading = format!("run {}{last}  {}{account}{resumed}", run.run, run.agent);
            lines.push((LineKind::File, heading));
        } else if issue.is_some() {
            lines.push((LineKind::File, "the prompt".to_owned()));
        }
        let added = Added::to(run);
        let above = added.above(is_last, run.resumed);
        let fix = fix_of(run).map(|faults| format!("Nook wrote this prompt to {faults}"));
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

/// What Nook added to the arguments and the variables of the agent of `run`.
fn start_lines(run: &AgentReport) -> Vec<Line> {
    if run.added.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![blank(), quiet("Nook added to the start of the agent:")];
    for added in run.added.describe() {
        lines.extend(all_lines(LineKind::Quiet, &added));
    }
    lines
}

fn issue_lines(issue: &Issue) -> Vec<Line> {
    let heading = format!("#{} {}", issue.number, issue.title);
    let rest = format!("{}\n\n{}", issue.url, issue.body);
    let mut lines = vec![(LineKind::Issue, heading)];
    lines.extend(all_lines(LineKind::Plain, &rest));
    lines
}

/// The prompt of `run`. A text that is above already, as that of one of the `later` runs
/// or of the `issue`, is only named.
fn prompt_lines(run: &AgentReport, later: &[AgentReport], issue: Option<&Issue>) -> Vec<Line> {
    let prompt = run.prompt.as_deref().map(str::trim_end);
    let Some(prompt) = prompt.filter(|prompt| !prompt.is_empty()) else {
        return vec![quiet(if run.resumed {
            "It was resumed without a text from you."
        } else {
            "No prompt was recorded."
        })];
    };
    if issue.is_some_and(|issue| issue.text() == prompt) {
        return vec![quiet("The text of the issue, as above.")];
    }
    if let Some(same) = later.iter().find(|later| later.prompt == run.prompt) {
        return vec![quiet(format!("The same prompt as in run {}.", same.run))];
    }
    all_lines(LineKind::Plain, prompt).collect()
}

#[cfg(test)]
mod tests {
    use nook_core::config::Sandbox;
    use nook_core::event::{AccountUsed, AgentExtended};
    use nook_core::issue::Issue;
    use nook_core::note::FORM;
    use nook_core::status::{AgentReport, TaskDetails};
    use nook_core::task::TaskState;
    use ratatui::crossterm::event::{Event, KeyCode};

    use super::{Added, lines, name, whole};
    use crate::app::App;
    use crate::doc::LineKind;
    use crate::fixtures::*;
    use crate::theme::Scheme;

    const POTETO: &str = "/pstack:poteto-mode";

    /// The details of a task whose agent had these `runs`.
    fn details(runs: Vec<AgentReport>) -> TaskDetails {
        let overview = task(1, TaskState::Passed, "all checks passed", 60);
        asked_in(results(&overview), runs).details
    }

    /// The lines of the text, without their kinds.
    fn shown(details: &TaskDetails) -> Vec<String> {
        let lines = lines(details, false).into_iter();
        lines.map(|(_, line)| line).collect()
    }

    #[test]
    fn what_nook_added_is_before_after_and_around_the_prompt() {
        let added = |prompt: &str, whole: &str| {
            let run = agent_run(1, "claude", prompt, whole);
            format!("{:?}", Added::to(&run))
        };
        let around = |before, after| format!("{:?}", Added::Around { before, after });
        let unclear = |whole| format!("{:?}", Added::Unclear(whole));
        let nothing = "Nothing";

        assert_eq!(added("Fix a", "Fix a"), nothing);
        assert_eq!(added("Fix a\n", "Fix a\n"), nothing);
        assert_eq!(added("Fix a", "\n Fix a\n\n"), nothing);
        assert_eq!(added("Fix a", "/skill Fix a"), around("/skill", ""));
        assert_eq!(
            added("Fix a", "Fix a\n\nBe brief."),
            around("", "Be brief.")
        );
        assert_eq!(added("検索", "前\n検索\n後"), around("前", "後"));
        // A conversation has the prompt without the blanks at its end.
        let told = "## Asked\nFix a\n## End";
        assert_eq!(added("Fix a\n\n", told), around("## Asked", "## End"));
        // It is not there as it was written.
        assert_eq!(added("Fix a", "Fix  a"), unclear("Fix  a"));
        assert_eq!(added("", "Hello"), unclear("Hello"));
        // It is there more than once.
        assert_eq!(added("fix", "/autofix fix"), unclear("/autofix fix"));
        assert_eq!(added("aa", "aaa"), unclear("aaa"));
    }

    #[test]
    fn the_account_of_each_run_is_there_if_there_is_more_than_one() {
        let work = AccountUsed {
            id: "00c0ffee".to_owned().try_into().unwrap(),
            name: "work".parse().unwrap(),
        };
        let mut first = agent_run(1, "claude", "Fix a", "Fix a");
        first.has_account = true;
        let second = AgentReport {
            account: Some(work),
            run: 2,
            resumed: true,
            ..first.clone()
        };
        let waits = agent_run(3, "claude", "Fix a", "Fix a");
        let headings = |runs: &[&AgentReport], names_accounts| {
            let runs = runs.iter().map(|run| (*run).clone()).collect();
            let lines = lines(&details(runs), names_accounts).into_iter();
            let headings = lines.filter(|(kind, _)| *kind == LineKind::File);
            headings.map(|(_, line)| line).collect::<Vec<_>>()
        };

        assert_eq!(headings(&[&first], false), [""; 0]);
        assert_eq!(
            headings(&[&first], true),
            ["run 1  claude  account default"]
        );
        // It is there also after the account was removed.
        assert_eq!(
            headings(&[&first, &second], false),
            [
                "run 2, the last one  claude  account work  resumed",
                "run 1  claude  account default",
            ]
        );
        // It is known only once the agent starts, and some agents have none.
        assert_eq!(
            headings(&[&first, &waits], true)[0],
            "run 3, the last one  claude"
        );
        assert_eq!(
            headings(&[&first, &waits], false),
            ["run 3, the last one  claude", "run 1  claude"]
        );
    }

    #[test]
    fn the_details_name_the_accounts_as_soon_as_there_are_several() {
        let overview = task(1, TaskState::Passed, "all checks passed", 60);
        let mut run = agent_run(1, "claude", "Fix a", "Fix a");
        run.has_account = true;
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        render(&mut app, 120, 34);
        let nothing = |_: &_| [String::new(), String::new()];
        open(&mut app, asked_in(results(&overview), vec![run]), &nothing);
        let account = "account default";
        assert!(!screen(&mut app).contains(account));
        for (accounts, is_named) in [
            (with_work(work()), true),
            (with_work(work()), true),
            (no_added_account(), false),
        ] {
            app.accounts = accounts;
            app.settle_details();
            let shown = screen(&mut app);
            assert_eq!(shown.contains(account), is_named, "{shown}");
        }
    }

    #[test]
    fn what_every_agent_is_told_about_notes_is_told_apart_from_the_prompt() {
        // Each word is also in what Nook adds.
        for prompt in ["Fix a", "task", "a note"] {
            let whole = format!("/skill {prompt}\n\n{FORM}");
            let run = agent_run(1, "claude", prompt, &whole);
            let expected = Added::Around {
                before: "/skill",
                after: FORM,
            };
            assert_eq!(Added::to(&run), expected);
        }
    }

    #[test]
    fn a_run_whose_agent_got_nothing_yet_shows_only_the_prompt() {
        let mut run = agent_run(1, "claude", "Fix a\n\nand b\n", "");
        run.agent_prompt = None;
        let details = details(vec![run]);

        assert_eq!(shown(&details), ["Fix a", "", "and b"]);
        assert_eq!(whole(&details), None);
    }

    #[test]
    fn a_task_that_ran_once_has_what_nook_added_where_the_agent_got_it() {
        let one = |whole: &str| details(vec![agent_run(1, "claude", "Fix a", whole)]);

        let nothing = one("Fix a");
        assert_eq!(shown(&nothing), ["Fix a"]);
        assert_eq!(whole(&nothing), None);

        let before = one("/skill Fix a");
        let expected = ["Nook added before the prompt: /skill", "", "Fix a"];
        assert_eq!(shown(&before), expected);
        assert_eq!(whole(&before), Some("/skill Fix a"));

        let after = one("Fix a\n\nBe brief.\nAsk nothing.");
        let expected = [
            "Nook added text after the prompt. See below.",
            "",
            "Fix a",
            "",
            "Nook added after the prompt:",
            "Be brief.",
            "Ask nothing.",
        ];
        assert_eq!(shown(&after), expected);

        let around = one("/skill Fix a\nBe brief.");
        let expected = [
            "Nook added text after the prompt. See below.",
            "Nook added before the prompt: /skill",
            "",
            "Fix a",
            "",
            "Nook added after the prompt: Be brief.",
        ];
        assert_eq!(shown(&around), expected);

        let unclear = one("Repair a\nnow");
        let expected = [
            "The agent got another text than the prompt. See below.",
            "",
            "Fix a",
            "",
            "The whole text that the agent got:",
            "Repair a",
            "now",
        ];
        assert_eq!(shown(&unclear), expected);
        assert_eq!(whole(&unclear), Some("Repair a\nnow"));
    }

    #[test]
    fn what_nook_added_to_the_start_is_below_the_prompt() {
        let mut run = agent_run(1, "claude", "Fix a", "Fix a");
        run.added = AgentExtended {
            args: vec!["--settings".to_owned(), "{}".to_owned()],
            variables: vec!["AGENT_CONFIG".to_owned()],
            sandbox: None,
        };
        let expected = |sandbox| {
            [
                "Fix a",
                "",
                "Nook added to the start of the agent:",
                sandbox,
                "--settings",
                "{}",
                "the variable AGENT_CONFIG",
            ]
        };
        assert_eq!(shown(&details(vec![run.clone()])), expected("no sandbox"));

        run.added.sandbox = Some(Sandbox::default());
        let reaches_nothing = "a sandbox for its commands, which reach no host";
        assert_eq!(
            shown(&details(vec![run.clone()])),
            expected(reaches_nothing)
        );

        let hosts = ["crates.io", "*.example.com"].map(str::to_owned).to_vec();
        run.added.sandbox = Some(Sandbox {
            hosts,
            write: vec!["~/.cache/uv".to_owned()],
            localhost: true,
        });
        let reaches = "a sandbox for its commands, which reach only crates.io, *.example.com, \
                       localhost and can also write in ~/.cache/uv";
        assert_eq!(shown(&details(vec![run])), expected(reaches));
    }

    #[test]
    fn every_run_is_there_with_its_agent_and_the_last_one_first() {
        let runs = vec![
            agent_run(1, "claude", "Fix a", "Fix a"),
            agent_run(2, "codex", "Fix b", "/skill Fix b"),
            // Run 3 was a recheck, which asks no agent.
            agent_run(4, "claude", "Fix b", "Fix b"),
        ];
        let details = details(runs);

        let expected = [
            "Asked in 3 runs, the last one first. More below.",
            "run 4, the last one  claude",
            "Fix b",
            "",
            "run 2  codex",
            "Nook added before the prompt: /skill",
            "",
            "The same prompt as in run 4.",
            "",
            "run 1  claude",
            "Fix a",
            "",
            "in the order it was asked",
            "1  the user, for run 1: Fix a",
            "2  the user, for run 2: Fix b",
        ];
        assert_eq!(shown(&details), expected);
        // Only an earlier run got more than the prompt.
        assert_eq!(whole(&details), None);
        assert_eq!(name(&details), "Fix b");
    }

    #[test]
    fn a_conversation_that_began_without_a_prompt_says_so() {
        let mut first = agent_run(1, "claude", "", "");
        (first.prompt, first.agent_prompt) = (None, None);
        let once = details(vec![first.clone()]);
        assert_eq!(shown(&once), ["No prompt was recorded."]);
        assert_eq!(name(&once), "not recorded");

        let mut other = first.clone();
        other.run = 2;
        let again = details(vec![first, other]);
        let expected = [
            "Asked in 2 runs, the last one first. More below.",
            "run 2, the last one  claude",
            "No prompt was recorded.",
            "",
            "run 1  claude",
            "No prompt was recorded.",
        ];
        assert_eq!(shown(&again), expected);
        assert_eq!(name(&details(Vec::new())), "not recorded");
    }

    /// The details of a task that ran once and was resumed with `prompt`.
    fn resumed_with(prompt: Option<&str>) -> Vec<AgentReport> {
        vec![
            agent_run(1, "claude", "Fix a", "Fix a"),
            resumed_run(2, prompt),
        ]
    }

    #[test]
    fn a_resumed_run_says_so_and_what_nook_told_the_agent_besides_the_text() {
        let runs = resumed_with(Some("Also fix b"));
        let whole_text = runs[1].agent_prompt.clone().unwrap();
        let resumed = details(runs.clone());
        let expected = [
            "Asked in 2 runs, the last one first. More below.",
            "run 2, the last one  claude  resumed",
            "Before this, Nook told it how the task stands.",
            "",
            "Also fix b",
            "",
            "run 1  claude",
            "Fix a",
            "",
            "in the order it was asked",
            "1  the user, for run 1: Fix a",
            "2  the user, for run 2: Also fix b",
        ];
        assert_eq!(shown(&resumed), expected);
        assert_eq!(whole(&resumed), Some(whole_text.as_str()));

        // The row about the text before the prompt is not in view below an issue.
        let mut from_issue = resumed;
        from_issue.issue = Some(issue(52));
        let top = &shown(&from_issue)[0];
        assert_eq!(top, "2 runs, last one first · Nook told it more");

        // Once another run came after it, no item of the list has all of the text.
        let last = agent_run(3, "claude", "Fix c", "Fix c");
        let earlier = shown(&details([runs, vec![last]].concat()));
        let at = earlier
            .iter()
            .position(|line| line == "run 2  claude  resumed");
        assert_eq!(
            earlier[at.unwrap() + 1..][..2],
            [
                "Nook added before the prompt:",
                "You go on with task 11, which had stopped. What you changed is still here, in \
                 this worktree and on the branch nook/11."
            ]
        );
    }

    #[test]
    fn a_run_that_was_resumed_without_a_text_says_that_and_what_the_agent_got() {
        let runs = resumed_with(None);
        let whole_text = runs[1].agent_prompt.clone().unwrap();
        let shown = shown(&details(runs));
        let expected = [
            "2 runs, last one first · Nook told it more",
            "run 2, the last one  claude  resumed",
            "It was resumed without a text from you.",
            "",
            "The whole text that the agent got:",
        ];
        assert_eq!(shown[..5], expected);
        assert!(shown.join("\n").contains(&whole_text), "{shown:?}");

        // On the terminal, the agent was told nothing.
        let mut runs = resumed_with(None);
        runs[1].agent_prompt = None;
        let expected = [
            "Asked in 2 runs, the last one first. More below.",
            "run 2, the last one  claude  resumed",
            "It was resumed without a text from you.",
        ];
        assert_eq!(super::tests::shown(&details(runs))[..3], expected);
    }

    #[test]
    fn a_resumed_run_that_got_nothing_from_nook_says_no_more_than_that() {
        let mut runs = resumed_with(Some("Also fix b"));
        runs[1].agent_prompt = Some("Also fix b".to_owned());
        let expected = [
            "Asked in 2 runs, the last one first. More below.",
            "run 2, the last one  claude  resumed",
            "Also fix b",
        ];
        assert_eq!(shown(&details(runs.clone()))[..3], expected);

        runs[1].agent_prompt = Some("Also fix b\n\nBe brief.".to_owned());
        let expected = [
            "2 runs, last one first · Nook told it more",
            "run 2, the last one  claude  resumed",
            "Also fix b",
        ];
        assert_eq!(shown(&details(runs))[..3], expected);
    }

    #[test]
    fn nothing_about_a_resumed_run_is_cut_in_60x24() {
        for prompt in [Some("Also fix b"), None] {
            let mut app = opened(resumed_with(prompt));
            let shown = text(&render(&mut app, 60, 24));
            let whole = shown_of(&mut app);
            for line in &whole[..3] {
                assert!(shown.contains(line.as_str()), "{line}: {shown}");
            }
        }
    }

    /// The lines of the text in the open details.
    fn shown_of(app: &mut App) -> Vec<String> {
        whole_text(app).lines().map(str::to_owned).collect()
    }

    #[test]
    fn the_name_is_the_first_line_that_has_text_or_what_is_fixed() {
        let named = |prompt| name(&details(vec![agent_run(1, "claude", prompt, prompt)]));
        assert_eq!(named("\n  \n  Fix a  \nb"), "Fix a");
        assert_eq!(named(" \n"), "nothing");
        let fix = fix_run(2, "claude", "Fix it", "Fix it");
        let expected = "fix: CI failed: test, conflict with main";
        assert_eq!(name(&details(vec![fix.clone()])), expected);

        // The user resumed the task without a word, once after what they asked for and once
        // after a fix.
        let asked = agent_run(1, "claude", "Fix a", "Fix a");
        let mut resumed = agent_run(3, "claude", "", "Go on");
        resumed.prompt = None;
        for runs in [
            vec![asked.clone(), resumed.clone()],
            vec![asked, fix, resumed],
        ] {
            assert_eq!(name(&details(runs)), "Fix a");
        }
    }

    #[test]
    fn the_issue_comes_first_and_its_text_is_not_repeated() {
        let from = |prompt: &str, whole: &str| {
            let mut details = details(vec![agent_run(1, "claude", prompt, whole)]);
            details.issue = Some(issue(52));
            details
        };
        let issue = issue(52);
        let the_issue = format!("#52 {}\n{}\n\n{}", issue.title, issue.url, issue.body);

        let same = from(&issue.text(), &issue.text());
        let expected = format!("{the_issue}\n\nthe prompt\nThe text of the issue, as above.");
        assert_eq!(shown(&same).join("\n"), expected);

        let longer = format!("{}\n\nKeep it short.", issue.text());
        let more = from(&longer, &format!("{POTETO} {longer}"));
        let expected = format!(
            "Nook added text before the prompt. See below.\n\n{the_issue}\n\nthe prompt\n\
             Nook added before the prompt: {POTETO}\n\n{longer}"
        );
        assert_eq!(shown(&more).join("\n"), expected);

        let both = from(&longer, &format!("{POTETO} {longer}\n\nBe brief."));
        let both = shown(&both).join("\n");
        let top = "Nook added text before and after the prompt. See below.\n\n#52";
        assert!(both.starts_with(top), "{both}");
        let end = format!("{longer}\n\nNook added after the prompt: Be brief.");
        assert!(both.ends_with(&end), "{both}");

        let mut again = more;
        again.agent_runs.insert(0, agent_run(1, "codex", "a", "a"));
        again.agent_runs[1].run = 2;
        let top = "2 runs, last one first · Nook added text before the prompt";
        let expected = format!("{top}\n\n{the_issue}\n\nrun 2, the last one  claude\n");
        let again = shown(&again).join("\n");
        assert!(again.starts_with(&expected), "{again}");
    }

    #[test]
    fn a_fix_says_that_nook_wrote_its_prompt() {
        let whole = format!("{POTETO} Fix what is wrong\n\nBe brief.");
        let fix = fix_run(2, "claude", "Fix what is wrong", &whole);
        let details = details(vec![agent_run(1, "claude", "Fix a", "Fix a"), fix]);

        let expected = [
            "2 runs, last one first · Nook added text after the prompt",
            "run 2, the last one  claude",
            "Nook added before the prompt: /pstack:poteto-mode",
            "Nook wrote this prompt to fix: CI failed: test, conflict with main",
            "Fix what is wrong",
            "",
            "Nook added after the prompt: Be brief.",
            "",
            "run 1  claude",
            "Fix a",
        ];
        assert_eq!(shown(&details), expected);
    }

    #[test]
    fn a_conversation_has_what_nook_told_the_agent_around_the_last_prompt() {
        let told = "The user wants to talk with you.\n\n## What the user asked for\n\nFix a\n\n\
                    ## Where the task stands\n\nfailed: test";
        let runs = vec![
            agent_run(1, "claude", "Fix a", "Fix a"),
            agent_run(2, "claude", "Fix a", told),
        ];

        let expected = [
            "2 runs, last one first · Nook added text after the prompt",
            "run 2, the last one  claude",
            "Nook added before the prompt, see the whole text: The user wants to tal…",
            "",
            "Fix a",
            "",
            "Nook added after the prompt:",
            "## Where the task stands",
            "",
            "failed: test",
            "",
            "run 1  claude",
            "The same prompt as in run 2.",
        ];
        assert_eq!(shown(&details(runs)), expected);
    }

    const SIZE: (u16, u16) = (120, 34);

    fn screen(app: &mut App) -> String {
        text(&render(app, SIZE.0, SIZE.1))
    }

    /// The details of a task whose agent had these `runs`, after `o`.
    fn opened(runs: Vec<AgentReport>) -> App {
        opened_from(None, runs)
    }

    /// Like [`opened`], for a task from `issue`.
    fn opened_from(issue: Option<Issue>, runs: Vec<AgentReport>) -> App {
        let overview = task(1, TaskState::Passed, "all checks passed", 60);
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        screen(&mut app);
        let mut results = asked_in(results(&overview), runs);
        results.details.issue = issue;
        open(&mut app, results, &named);
        press_keys(&mut app, "o");
        screen(&mut app);
        app
    }

    /// All lines of the text in view, as they are copied.
    fn whole_text(app: &mut App) -> String {
        let pager = app.details.as_mut().unwrap().pager().unwrap();
        let lines = (0..pager.doc.len()).map(|line| pager.doc.cells(line).concat());
        lines.collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn the_whole_text_of_the_last_run_is_the_next_item_as_the_agent_got_it() {
        let text = "/skill  Fix a\n\n\tBe brief.\n  Ask nothing.";
        let mut app = opened(vec![agent_run(1, "claude", "Fix a", text)]);
        assert!(!whole_text(&mut app).contains(text));

        app.event(Event::Key(KeyCode::Char('j').into()));
        answer(&mut app, &named);

        let shown = screen(&mut app);
        assert!(shown.contains("▸ the whole text for the agent"), "{shown}");
        assert!(
            shown.contains("╭─ the whole text for the agent ─"),
            "{shown}"
        );
        assert_eq!(whole_text(&mut app), text);

        // Without more than the prompt, there is nothing else to read.
        let mut plain = opened(vec![agent_run(1, "claude", "Fix a", "Fix a")]);
        assert!(!screen(&mut plain).contains("whole text"));
    }

    #[test]
    fn a_long_prompt_does_not_hide_that_there_is_an_earlier_run() {
        let long = "One more line.\n".repeat(100);
        let mut app = opened(vec![
            agent_run(1, "codex", "The first prompt", "The first prompt"),
            agent_run(2, "claude", &long, &long),
        ]);
        let top = screen(&mut app);
        assert!(
            top.contains("Asked in 2 runs, the last one first."),
            "{top}"
        );

        press_keys(&mut app, "lG");
        let end = screen(&mut app);
        assert!(end.contains("run 1  codex"), "{end}");
        assert!(end.contains("The first prompt"), "{end}");
    }

    /// The rows of the text that are in view in 80x24.
    fn rows_in_80x24(app: &mut App) -> Vec<String> {
        let shown = text(&render(app, 80, 24));
        let rows = shown
            .lines()
            .skip_while(|row| !row.contains("╭─ what was asked ─"));
        let rows = rows.skip(1).take_while(|row| !row.contains('╰'));
        rows.map(|row| row.replace(['┃', '│'], "").trim().to_owned())
            .collect()
    }

    #[test]
    fn in_80x24_the_start_of_the_last_prompt_is_in_view() {
        let last = "Fix b\n\nIt fails on Mondays.\nNobody knows why.";
        let mut app = opened(vec![
            agent_run(1, "codex", "Fix a", "Fix a"),
            agent_run(2, "claude", last, &format!("/skill {last}")),
        ]);

        let expected = [
            "Asked in 2 runs, the last one first. More below.",
            "run 2, the last one  claude",
            "Nook added before the prompt: /skill",
            "",
            "Fix b",
        ];
        assert_eq!(rows_in_80x24(&mut app), expected);
    }

    #[test]
    fn a_long_text_before_the_prompt_leaves_its_start_in_view_in_80x24() {
        const CUT: &str =
            "Nook added before the prompt, see the whole text: Work as it is usual h…";
        let rules = "Work as it is usual here.\nRead the rules first.\n\n".repeat(10);
        let whole = format!("{rules}Fix b\n\n{FORM}");
        let last = agent_run(2, "claude", "Fix b", &whole);

        let mut app = opened(vec![last.clone()]);
        let expected = [
            "Nook added text after the prompt. See below.",
            CUT,
            "",
            "Fix b",
            "",
        ];
        assert_eq!(rows_in_80x24(&mut app), expected);
        // What the row names is in the list, and has the rest.
        let drawn = text(&render(&mut app, 80, 24));
        assert!(drawn.contains("  the whole text for the agent"), "{drawn}");
        app.event(Event::Key(KeyCode::Char('j').into()));
        answer(&mut app, &named);
        render(&mut app, 80, 24);
        assert_eq!(whole_text(&mut app), whole);

        let first = agent_run(1, "codex", "Fix a", "Fix a");
        let mut app = opened(vec![first.clone(), last]);
        let expected = [
            "2 runs, last one first · Nook added text after the prompt",
            "run 2, the last one  claude",
            CUT,
            "",
            "Fix b",
        ];
        assert_eq!(rows_in_80x24(&mut app), expected);

        // More is wrong than fits into a row.
        let mut fix = fix_run(2, "claude", "Fix b", &whole);
        fix.fix.extend(fix.fix.clone());
        let mut app = opened(vec![first, fix]);
        let expected = [
            "2 runs, last one first · Nook added text after the prompt",
            "run 2, the last one  claude",
            CUT,
            "Nook wrote this prompt to fix: CI failed: test, conflict with main, CI …",
            "Fix b",
        ];
        assert_eq!(rows_in_80x24(&mut app), expected);
    }

    #[test]
    fn of_an_earlier_run_nothing_is_cut_because_no_item_has_the_rest() {
        let whole = "Read the rules first.\nAsk nothing.\nFix a";
        let mut fix = fix_run(1, "codex", "Fix a", whole);
        fix.fix.extend(fix.fix.clone());
        let last = agent_run(2, "claude", "Fix b", "Fix b");

        let faults = "CI failed: test, conflict with main";
        let expected = [
            "Asked in 2 runs, the last one first. More below.",
            "run 2, the last one  claude",
            "Fix b",
            "",
            "run 1  codex",
            "Nook added before the prompt:",
            "Read the rules first.",
            "Ask nothing.",
            "",
            &format!("Nook wrote this prompt to fix: {faults}, {faults}"),
            "Fix a",
        ];
        assert_eq!(shown(&details(vec![fix, last])), expected);
    }

    #[test]
    fn a_text_is_beside_its_heading_if_both_fit_into_72_cells() {
        let around = |before: &str, after: &str| {
            let whole = format!("{before} Fix a {after}");
            shown(&details(vec![agent_run(1, "claude", "Fix a", &whole)]))
        };
        // With the space after it, the heading takes 30 cells before the prompt, and 29
        // after it.
        for (letter, cells) in [("x", 1), ("検", 2)] {
            let before = letter.repeat(42 / cells);
            let after = format!("{before}x");
            let fits = around(&before, &after);
            assert_eq!(fits[1], format!("Nook added before the prompt: {before}"));
            assert_eq!(fits[5..], [format!("Nook added after the prompt: {after}")]);

            let (before, after) = (format!("{before}x"), format!("{after}x"));
            let too_long = around(&before, &after);
            let begin = letter.repeat(21 / cells);
            let cut = format!("Nook added before the prompt, see the whole text: {begin}…");
            assert_eq!(too_long[1], cut);
            assert_eq!(too_long[5..], ["Nook added after the prompt:", &after]);
        }

        // An escape is drawn in 6 cells.
        for (letters, is_cut) in [(36, false), (37, true)] {
            let before = format!("\u{1b}{}", "x".repeat(letters));
            let row = &around(&before, "")[0];
            assert_eq!(row.contains("see the whole text"), is_cut, "{row:?}");
        }
    }

    /// Fails unless each of `parts` is on the screen below the one before it.
    fn assert_order(app: &mut App, parts: &[&str]) {
        let shown = screen(app);
        let mut rows = shown.lines();
        for part in parts {
            let found = rows.any(|row| row.contains(part));
            assert!(found, "{part:?} is not next on\n{shown}");
        }
    }

    #[test]
    fn the_order_on_the_screen_is_the_order_in_which_the_agent_got_it() {
        const BEFORE: &str = "│ Nook added before the prompt: /skill ";
        const AFTER: &str = "│ Nook added after the prompt: Be brief. ";
        let both = "/skill Fix a\n\nBe brief.";
        let run = |number, whole: &str| agent_run(number, "claude", "Fix a", whole);

        let mut app = opened(vec![run(1, "/skill Fix a")]);
        assert_order(&mut app, &[BEFORE, "│ Fix a "]);
        let mut app = opened(vec![run(1, "Fix a\n\nBe brief.")]);
        assert_order(&mut app, &["│ Fix a ", AFTER]);
        let mut app = opened(vec![run(1, both)]);
        assert_order(&mut app, &[BEFORE, "│ Fix a ", AFTER]);

        let first = agent_run(1, "codex", "Fix b", "/skill Fix b\n\nBe brief.");
        for last in [run(2, both), fix_run(2, "claude", "Fix a", both)] {
            let mut app = opened(vec![first.clone(), last]);
            let last = ["│ run 2, the last one ", BEFORE, "│ Fix a ", AFTER];
            let first = ["│ run 1  codex ", BEFORE, "│ Fix b ", AFTER];
            assert_order(&mut app, &[last, first].concat());
        }

        let mut app = opened_from(Some(issue(52)), vec![run(1, both)]);
        let parts = ["│ #52 ", "│ the prompt ", BEFORE, "│ Fix a ", AFTER];
        assert_order(&mut app, &parts);
    }

    #[test]
    fn what_is_said_at_the_top_is_one_row_in_80_columns() {
        let cases = [
            ("Fix it", "Nook added text after the prompt"),
            ("/skill Fix it", "Nook added text after the prompt"),
            ("Repair", "The agent got another text than the prompt"),
        ];
        for (whole, said) in cases {
            let mut runs: Vec<_> = (1..100).map(|run| agent_run(run, "a", "b", "b")).collect();
            runs.push(agent_run(100, "claude", "Fix", whole));

            let rows = rows_in_80x24(&mut opened(runs));

            assert_eq!(rows[0], format!("100 runs, last one first · {said}"));
            assert_eq!(rows[1], "run 100, the last one  claude");
        }
    }

    #[test]
    fn no_text_of_a_run_controls_the_terminal() {
        let bad = "a\u{1b}[2J\u{202e}b";
        let mut app = opened(vec![
            agent_run(1, bad, bad, bad),
            agent_run(2, bad, "Fix a", &format!("{bad} Fix a {bad}")),
        ]);
        for keys in ["", "j"] {
            press_keys(&mut app, keys);
            let shown = screen(&mut app);
            assert!(shown.contains("a\\u{1b}[2J"), "{shown}");
            assert!(!shown.replace('\n', "").contains(controls), "{shown}");
        }
    }
}
