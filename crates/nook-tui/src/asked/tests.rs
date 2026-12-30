use nook_protocol::config::Sandbox;
use nook_protocol::event::{AccountUsed, AgentExtended};
use nook_protocol::issue::Issue;
use nook_protocol::note::FORM;
use nook_protocol::status::{AgentReport, TaskDetails};
use nook_protocol::task::TaskState;

use super::{Added, lines, name, whole};
use crate::app::App;
use crate::doc::LineKind;
use crate::fixtures::*;
use crate::theme::Scheme;

use ratatui::crossterm::event::{Event, KeyCode};

const POTETO: &str = "/pstack:poteto-mode";

/// The details of a task whose agent had these `runs`.
fn details(runs: Vec<AgentReport>) -> TaskDetails {
    let overview = task(1, TaskState::Passed, "all checks passed", 60);
    *asked_in(results(&overview), runs).details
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
    rows.map(|row| row.replace('│', "").trim().to_owned())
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
    assert_eq!(rows_in_80x24(&mut app)[..5], expected);
}

#[test]
fn a_long_text_before_the_prompt_leaves_its_start_in_view_in_80x24() {
    const CUT: &str = "Nook added before the prompt, see the whole text: Work as it is usual h…";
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
    assert_eq!(rows_in_80x24(&mut app)[..5], expected);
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
    assert_eq!(rows_in_80x24(&mut app)[..5], expected);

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
    assert_eq!(rows_in_80x24(&mut app)[..5], expected);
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
