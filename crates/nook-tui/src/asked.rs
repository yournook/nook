//! What the agent of each run was asked, and what Nook added to that.
//!
//! What a person wrote is in the color of text, and what Nook says or added is dim and
//! named in words.

use nook_core::issue::Issue;
use nook_core::note::FORM;
use nook_core::status::{AgentReport, TaskDetails};

use crate::doc::LineKind;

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

    /// What is said above the prompt, so that the user knows without scrolling.
    fn summary(&self) -> Option<&'static str> {
        match self {
            Self::Nothing => None,
            Self::Unclear(_) => Some("The agent got another text than the prompt"),
            Self::Around { after: "", .. } => Some("Nook added text before the prompt"),
            Self::Around { before: "", .. } => Some("Nook added text after the prompt"),
            Self::Around { .. } => Some("Nook added text before and after the prompt"),
        }
    }

    fn lines(&self) -> Vec<Line> {
        let parts = match *self {
            Self::Nothing => return Vec::new(),
            Self::Unclear(whole) => {
                let mut lines = vec![blank(), quiet("The whole text that the agent got:")];
                lines.extend(all_lines(LineKind::Plain, whole));
                return lines;
            }
            Self::Around { before, after } => [("before", before), ("after", after)],
        };
        let mut lines = Vec::new();
        for (place, text) in parts {
            if text.is_empty() {
                continue;
            }
            lines.push(blank());
            let heading = format!("Nook added {place} it:");
            if text.contains('\n') {
                lines.push(quiet(heading));
                lines.extend(all_lines(LineKind::Quiet, text));
            } else {
                lines.push(quiet(format!("{heading} {text}")));
            }
        }
        lines
    }
}

fn blank() -> Line {
    (LineKind::Plain, String::new())
}

fn quiet(text: impl Into<String>) -> Line {
    (LineKind::Quiet, text.into())
}

fn all_lines(kind: LineKind, text: &str) -> impl Iterator<Item = Line> {
    let lines = text.trim_end().split('\n');
    lines.map(move |line| (kind, line.to_owned()))
}

/// What is wrong that the agent of `run` was to fix, or `None` if it was no fix.
fn fix_of(run: &AgentReport) -> Option<String> {
    let faults: Vec<String> = run.fix.iter().map(ToString::to_string).collect();
    (!faults.is_empty()).then(|| format!("fix: {}", faults.join(", ")))
}

/// The last run in the fewest words.
pub(crate) fn name(details: &TaskDetails) -> String {
    let Some(run) = details.agent_runs.last() else {
        return "not recorded".to_owned();
    };
    fix_of(run).unwrap_or_else(|| {
        let prompt = run.prompt.as_deref().unwrap_or("not recorded");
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
/// last one got more than the prompt. It fits into the 72 cells that the text has in 80
/// columns, because only five rows are in view in 80x24.
fn top_row(runs: &[AgentReport]) -> Option<String> {
    let added = runs.last().and_then(|run| Added::to(run).summary());
    match (runs.len(), added) {
        (0 | 1, added) => added.map(|added| format!("{added}. See below.")),
        (count, None) => Some(format!(
            "Asked in {count} runs, the last one first. The rest is below."
        )),
        (count, Some(added)) => Some(format!("{count} runs, last one first · {added}")),
    }
}

/// The issue that the task is from, and what every run was asked, the last one first.
pub(crate) fn lines(details: &TaskDetails) -> Vec<Line> {
    let runs = &details.agent_runs;
    let issue = details.issue.as_ref();
    let several = runs.len() > 1;
    let mut lines: Vec<Line> = top_row(runs).map(quiet).into_iter().collect();
    // The heading of a run stands out without an empty row, which the prompt can use.
    if !lines.is_empty() && (issue.is_some() || !several) {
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
            let last = if is_last { ", the last one" } else { "" };
            let agent = run.agent.as_deref().unwrap_or("unknown agent");
            let heading = format!("run {}{last}  {agent}", run.run);
            lines.push((LineKind::File, heading));
        } else if issue.is_some() {
            lines.push((LineKind::File, "the prompt".to_owned()));
        }
        lines.extend(prompt_lines(run, &runs[at + 1..], issue));
        lines.extend(Added::to(run).lines());
    }
    lines
}

fn issue_lines(issue: &Issue) -> Vec<Line> {
    let text = format!(
        "#{} {}\n{}\n\n{}",
        issue.number, issue.title, issue.url, issue.body
    );
    all_lines(LineKind::Plain, &text).collect()
}

/// The prompt of `run`. A text that is above already, as that of one of the `later` runs
/// or of the `issue`, is only named.
fn prompt_lines(run: &AgentReport, later: &[AgentReport], issue: Option<&Issue>) -> Vec<Line> {
    let prompt = run.prompt.as_deref().map(str::trim_end);
    let Some(prompt) = prompt.filter(|prompt| !prompt.is_empty()) else {
        return vec![quiet("No prompt was recorded.")];
    };
    if issue.is_some_and(|issue| issue.text() == prompt) {
        return vec![quiet("The text of the issue, as above.")];
    }
    if let Some(same) = later.iter().find(|later| later.prompt == run.prompt) {
        return vec![quiet(format!("The same prompt as in run {}.", same.run))];
    }
    let mut lines = Vec::new();
    if let Some(fix) = fix_of(run) {
        lines.push(quiet(fix));
        lines.push(quiet("Nook wrote this prompt, and you confirmed it."));
        lines.push(blank());
    }
    lines.extend(all_lines(LineKind::Plain, prompt));
    lines
}

#[cfg(test)]
mod tests {
    use nook_core::note::FORM;
    use nook_core::status::{AgentReport, TaskDetails};
    use nook_core::task::TaskState;
    use ratatui::crossterm::event::{Event, KeyCode};

    use super::{Added, lines, name, whole};
    use crate::app::App;
    use crate::fixtures::{
        agent_run, answer, app, asked_in, controls, fix_run, issue, named, open, press_keys,
        render, results, task, text,
    };
    use crate::theme::Scheme;

    const POTETO: &str = "/pstack:poteto-mode";

    /// The details of a task whose agent had these `runs`.
    fn details(runs: Vec<AgentReport>) -> TaskDetails {
        let overview = task(1, TaskState::Passed, "all checks passed", 60);
        asked_in(results(&overview), runs).details
    }

    /// The lines of the text, without their kinds.
    fn shown(details: &TaskDetails) -> Vec<String> {
        lines(details).into_iter().map(|(_, line)| line).collect()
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
    fn a_task_that_ran_once_says_at_the_top_that_nook_added_something() {
        let one = |whole: &str| details(vec![agent_run(1, "claude", "Fix a", whole)]);

        let nothing = one("Fix a");
        assert_eq!(shown(&nothing), ["Fix a"]);
        assert_eq!(whole(&nothing), None);

        let before = one("/skill Fix a");
        let expected = [
            "Nook added text before the prompt. See below.",
            "",
            "Fix a",
            "",
            "Nook added before it: /skill",
        ];
        assert_eq!(shown(&before), expected);
        assert_eq!(whole(&before), Some("/skill Fix a"));

        let after = one("Fix a\n\nBe brief.\nAsk nothing.");
        let expected = [
            "Nook added text after the prompt. See below.",
            "",
            "Fix a",
            "",
            "Nook added after it:",
            "Be brief.",
            "Ask nothing.",
        ];
        assert_eq!(shown(&after), expected);

        let around = one("/skill Fix a\nBe brief.");
        let expected = [
            "Nook added text before and after the prompt. See below.",
            "",
            "Fix a",
            "",
            "Nook added before it: /skill",
            "",
            "Nook added after it: Be brief.",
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
    fn every_run_is_there_with_its_agent_and_the_last_one_first() {
        let runs = vec![
            agent_run(1, "claude", "Fix a", "Fix a"),
            agent_run(2, "codex", "Fix b", "/skill Fix b"),
            // Run 3 was a recheck, which asks no agent.
            agent_run(4, "claude", "Fix b", "Fix b"),
        ];
        let details = details(runs);

        let expected = [
            "Asked in 3 runs, the last one first. The rest is below.",
            "run 4, the last one  claude",
            "Fix b",
            "",
            "run 2  codex",
            "The same prompt as in run 4.",
            "",
            "Nook added before it: /skill",
            "",
            "run 1  claude",
            "Fix a",
        ];
        assert_eq!(shown(&details), expected);
        // Only an earlier run got more than the prompt.
        assert_eq!(whole(&details), None);
        assert_eq!(name(&details), "Fix b");
    }

    #[test]
    fn a_task_from_before_the_prompts_were_recorded_says_so() {
        let mut old = agent_run(1, "", "", "");
        (old.agent, old.prompt, old.agent_prompt) = (None, None, None);
        let once = details(vec![old.clone()]);
        assert_eq!(shown(&once), ["No prompt was recorded."]);
        assert_eq!(name(&once), "not recorded");

        let mut other = old.clone();
        other.run = 2;
        let again = details(vec![old, other]);
        let expected = [
            "Asked in 2 runs, the last one first. The rest is below.",
            "run 2, the last one  unknown agent",
            "No prompt was recorded.",
            "",
            "run 1  unknown agent",
            "No prompt was recorded.",
        ];
        assert_eq!(shown(&again), expected);
        assert_eq!(name(&details(Vec::new())), "not recorded");
    }

    #[test]
    fn the_name_is_the_first_line_that_has_text_or_what_is_fixed() {
        let named = |prompt| name(&details(vec![agent_run(1, "claude", prompt, prompt)]));
        assert_eq!(named("\n  \n  Fix a  \nb"), "Fix a");
        assert_eq!(named(" \n"), "nothing");
        let fix = fix_run(2, "claude", "Fix it", "Fix it");
        let expected = "fix: CI failed: test, conflict with main";
        assert_eq!(name(&details(vec![fix])), expected);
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
             {longer}\n\nNook added before it: {POTETO}"
        );
        assert_eq!(shown(&more).join("\n"), expected);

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
        let whole = format!("{POTETO} Fix what is wrong");
        let fix = fix_run(2, "claude", "Fix what is wrong", &whole);
        let details = details(vec![agent_run(1, "claude", "Fix a", "Fix a"), fix]);

        let expected = [
            "2 runs, last one first · Nook added text before the prompt",
            "run 2, the last one  claude",
            "fix: CI failed: test, conflict with main",
            "Nook wrote this prompt, and you confirmed it.",
            "",
            "Fix what is wrong",
            "",
            "Nook added before it: /pstack:poteto-mode",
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
            "2 runs, last one first · Nook added text before and after the prompt",
            "run 2, the last one  claude",
            "Fix a",
            "",
            "Nook added before it:",
            "The user wants to talk with you.",
            "",
            "## What the user asked for",
            "",
            "Nook added after it:",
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
        let overview = task(1, TaskState::Passed, "all checks passed", 60);
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        screen(&mut app);
        open(&mut app, asked_in(results(&overview), runs), &named);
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
    fn in_80x24_three_rows_of_the_last_prompt_are_in_view() {
        let last = "Fix b\n\nIt fails on Mondays.\nNobody knows why.";
        let mut app = opened(vec![
            agent_run(1, "codex", "Fix a", "Fix a"),
            agent_run(2, "claude", last, &format!("/skill {last}")),
        ]);

        let expected = [
            "2 runs, last one first · Nook added text before the prompt",
            "run 2, the last one  claude",
            "Fix b",
            "",
            "It fails on Mondays.",
        ];
        assert_eq!(rows_in_80x24(&mut app), expected);
    }

    #[test]
    fn what_is_said_at_the_top_is_one_row_in_80_columns() {
        let cases = [
            ("/skill Fix", "Nook added text before the prompt"),
            ("Fix it", "Nook added text after the prompt"),
            (
                "/skill Fix it",
                "Nook added text before and after the prompt",
            ),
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
