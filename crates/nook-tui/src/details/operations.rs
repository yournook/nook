//! What the agent of a task did in each run, as the details show it.
//!
//! Each operation that Nook refused is an item of its own, from the events of the task. All
//! operations of a run are the text of one item, which is read only when it is chosen, so that
//! a long list costs nothing before.

use nook_client::text::one_line;
use nook_core::operation::log::Line;
use nook_core::operation::{Answer, Refusal};
use nook_core::status::{AgentReport, OperationsLog, OperationsSource, TaskDetails};
use nook_core::task::TaskState;

use super::{Item, ItemId, Section, Show, Tone, of_run, section};
use crate::doc::LineKind;
use crate::motion::Mark;
use crate::reader::Source;

/// What is in front of an operation that Nook refused.
pub(crate) const REFUSED: &str = "✗";

/// The most characters of a row, so that a row is never split into two lines of a text.
const MOST_SHOWN: usize = 1000;

/// What is said above each list.
const CANNOT_SEE: &str = "The agent said this before each operation. Nook cannot see what a \
                          script does that the agent started.";

/// The operations of every run whose agent has started, the last run first.
pub(super) fn operations(details: &TaskDetails) -> Option<Section> {
    let runs = details.agent_runs.iter().rev();
    let runs: Vec<_> = runs
        .filter(|run| run.operations.source != OperationsSource::NotStarted)
        .collect();
    let refused = runs.iter().flat_map(|run| refused(details, run));
    let lists = runs.iter().map(|run| list(details, run));
    let gates = runs.iter().filter_map(|run| gates_during(details, run));
    let items: Vec<Item> = refused.chain(lists).chain(gates).collect();
    (!items.is_empty()).then(|| section(&heading(&runs), Tone::Busy, items))
}

/// What became of the gates before the agent of `run` ended, if the project has any.
fn gates_during(details: &TaskDetails, run: &AgentReport) -> Option<Item> {
    let said = one_line(&run.gates_during.as_ref()?.describe());
    let text = format!("The agent {}: {said}.\n", one_line(&run.agent));
    Some(Item {
        title: of_run(details, "gates before it ended", run.run),
        ..Item::new(ItemId::GatesDuring(run.run), said, Show::Text(text))
    })
}

/// The list of a run, if Nook heard of its operations.
fn known(run: &AgentReport) -> Option<&OperationsLog> {
    let log = run.operations.log.as_ref();
    log.filter(|_| run.operations.source == OperationsSource::Hook)
}

/// How many operations Nook refused in `runs`, and how many others there were, as far as
/// that is known.
fn heading(runs: &[&AgentReport]) -> String {
    let refused: u32 = runs.iter().map(|run| run.operations.refused).sum();
    let logs: Vec<_> = runs.iter().filter_map(|run| known(run)).collect();
    let total: usize = logs.iter().map(|log| log.total).sum();
    let in_logs = runs.iter().filter(|run| known(run).is_some());
    let refused_in_logs: usize = in_logs.map(|run| run.operations.refused as usize).sum();
    let others = total.saturating_sub(refused_in_logs);
    let is_whole = logs.len() == runs.len() && logs.iter().all(|log| !log.is_cut);
    // They are short, because the column is narrow and cuts what does not fit.
    let counts = match (refused, logs.is_empty()) {
        (0, true) => "not known".to_owned(),
        (_, true) => format!("{refused} refused, ? others"),
        (_, false) if !is_whole => format!("{refused} refused, {others}+ others"),
        (_, false) if others == 1 => format!("{refused} refused, 1 other"),
        (_, false) => format!("{refused} refused, {others} others"),
    };
    format!("what the agent did  {counts}")
}

/// An item for each of the last operations that Nook refused in `run`.
fn refused(details: &TaskDetails, run: &AgentReport) -> Vec<Item> {
    let operations = &run.operations;
    let earlier = (operations.refused as usize).saturating_sub(operations.last_refused.len());
    let of = |name: &str| of_run(details, name, run.run);
    let right = of("").trim().to_owned();
    let items = operations.last_refused.iter().zip(earlier..);
    let mut items: Vec<Item> = items
        .map(|(refused, at)| {
            let (kind, about) = refused.operation.describe();
            let what = format!("{kind}  {}", one_line(&about));
            let Refusal { reason, instead } = &refused.refusal;
            // Each is one line, so that no command can look like a reason.
            let lines = vec![
                (LineKind::Failure, what.clone()),
                (LineKind::Plain, String::new()),
                (LineKind::Plain, one_line(reason)),
                (LineKind::Plain, String::new()),
                (
                    LineKind::Quiet,
                    format!("The agent was told: {}", one_line(instead)),
                ),
            ];
            // The row has little room, and the rule is after what every reason begins with.
            let short = reason.split_once("because ").map_or(&**reason, |it| it.1);
            Item {
                mark: Some((Mark::Still(REFUSED), Tone::Bad)),
                right: right.clone(),
                about: Some(short.to_owned()),
                title: of("refused by Nook"),
                ..Item::new(ItemId::Refused(run.run, at), what, Show::Styled(lines))
            }
        })
        .collect();
    if earlier > 0 {
        let text = format!(
            "Nook refused {earlier} more before these. They are in the list of every operation, \
             marked with {REFUSED}, unless the logs were deleted.\n"
        );
        items.push(Item {
            is_dim: true,
            right,
            ..Item::new(
                ItemId::RefusedEarlier(run.run),
                format!("{earlier} more before these"),
                Show::Text(text),
            )
        });
    }
    items
}

/// Whether the agent of `run` works now.
fn is_running(details: &TaskDetails, run: &AgentReport) -> bool {
    details.task.state == TaskState::Running && run.run == details.runs
}

/// The item with every operation of `run`, or with the reason why there is none to show.
fn list(details: &TaskDetails, run: &AgentReport) -> Item {
    let is_running = is_running(details, run);
    let nothing = |text: &str, why: String| {
        let id = ItemId::Operations(run.run);
        Item::new(id, of_run(details, text, run.run), Show::Text(why))
    };
    let agent = one_line(&run.agent);
    match (run.operations.source, &run.operations.log) {
        (OperationsSource::NoKind, _) => nothing(
            "not known, it has no kind",
            format!(
                "Nook does not know what the agent {agent} did, because it has no `kind` in \
                 nook.toml. Nook can ask only an agent whose kind it knows.\n"
            ),
        ),
        (OperationsSource::NoHook, _) => nothing(
            "not known, its kind cannot tell",
            format!(
                "Nook does not know what the agent {agent} did, because agents of its kind \
                 cannot report their operations.\n"
            ),
        ),
        (OperationsSource::Unheard, _) => nothing(
            "not known, its hooks did not run",
            format!(
                "Nook does not know what the agent {agent} did, because it did not run its \
                 hooks. Nook could not have refused anything either.\n"
            ),
        ),
        (OperationsSource::NotStarted | OperationsSource::Hook, None) => nothing(
            "the list is not there",
            "There is no list of the operations. The logs of the task were deleted, or the \
             agent could not be started.\n"
                .to_owned(),
        ),
        (_, Some(log)) if log.total == 0 && !is_running => nothing(
            "it reported no operation",
            format!(
                "The agent {agent} reported no operation. Nook cannot tell whether it did \
                 nothing.\n"
            ),
        ),
        (_, Some(log)) => {
            let at_least = if log.is_cut { "at least " } else { "" };
            Item {
                right: format!("{at_least}{}", log.total),
                note: Some(CANNOT_SEE.to_owned()),
                grows: is_running,
                ..Item::new(
                    ItemId::Operations(run.run),
                    of_run(details, "every operation", run.run),
                    Show::Read(Source::Operations { run: run.run }),
                )
            }
        }
    }
}

/// The run whose operations are counted again and again, because the agent works.
pub(super) fn growing(details: &TaskDetails) -> Option<u32> {
    let run = details.agent_runs.last()?;
    known(run).filter(|_| is_running(details, run))?;
    Some(run.run)
}

/// Takes in how many operations the agent of `run` has done now, and whether there were more.
pub(super) fn count(details: &mut TaskDetails, run: u32, (total, is_cut): (usize, bool)) {
    let mut runs = details.agent_runs.iter_mut();
    let report = runs.find(|report| report.run == run);
    if let Some(log) = report.and_then(|report| report.operations.log.as_mut()) {
        (log.total, log.is_cut) = (total, is_cut);
    }
}

/// A row for each operation in `lines`, which are whole lines of the file. A line that cannot
/// be read is left out, as everywhere.
pub(crate) fn rows(lines: &[u8]) -> Vec<u8> {
    let mut rows = String::new();
    for line in lines.split(|&byte| byte == b'\n') {
        let row = match Line::read(line) {
            Some(Line::Operation(logged)) => {
                let mark = match logged.answer {
                    Answer::Allow => " ",
                    Answer::Refuse(_) => REFUSED,
                };
                let (kind, about) = logged.operation.describe();
                format!("{mark} {kind:<8}  {}", one_line(&about))
            }
            Some(Line::Cut { .. }) => "  There were more, but the list was full.".to_owned(),
            Some(Line::Ended { .. }) | None => continue,
        };
        match row.char_indices().nth(MOST_SHOWN) {
            Some((end, _)) => rows.extend([&row[..end], "…"]),
            None => rows.push_str(&row),
        }
        rows.push('\n');
    }
    rows.into_bytes()
}

#[cfg(test)]
mod tests {
    use nook_core::during::{GatesDuring, HearsGates};
    use nook_core::operation::{Answer, Operation};
    use nook_core::status::{AgentReport, LAST_REFUSED, OperationsSource};
    use nook_core::task::{TaskId, TaskState};
    use ratatui::buffer::Buffer;
    use ratatui::style::Modifier;
    use unicode_segmentation::UnicodeSegmentation;

    use crate::app::App;
    use crate::fixtures::*;
    use crate::reader::{Counted, Piece, Read, Source};
    use crate::text::width;
    use crate::theme::Scheme;

    const SIZE: (u16, u16) = (132, 40);

    fn screen(app: &mut App) -> String {
        text(&render(app, SIZE.0, SIZE.1))
    }

    /// The details of a task that has stopped and had these `runs`.
    fn stopped(runs: Vec<AgentReport>) -> App {
        let overview = task(11, TaskState::Error, "agent: exit code 1", 300);
        open_runs(Scheme::Plain, SIZE, &overview, runs)
    }

    #[track_caller]
    fn assert_in_order(screen: &str, parts: &[&str]) {
        let mut from = 0;
        for part in parts {
            let at = screen[from..].find(part);
            from += at.unwrap_or_else(|| panic!("{part:?} is not next in\n{screen}")) + part.len();
        }
    }

    #[test]
    fn refused_operations_come_first_with_the_rule_and_the_reason() {
        let first = heard_run(1, 1, &["git push"]);
        let second = heard_run(2, 5, &["git push -f", "git push origin"]);
        let mut app = stopped(vec![first, second]);
        let list = [
            "what the agent did  3 refused, 3 others",
            "✗ command  git push -f",
            "run 2",
            "the rule \"git push\" of Nook forbids",
            "✗ command  git push origin",
            "✗ command  git push ",
            "run 1",
            "every operation  run 2",
            "every operation  run 1",
            "logs",
        ];
        assert_in_order(&screen(&mut app), &list);

        go_down_to(&mut app, "refused by Nook  run 2");
        press_keys(&mut app, "j");
        let shown = screen(&mut app);
        for part in [
            "─ refused by Nook  run 2 ─",
            "Nothing of this ran, because the rule \"git push\"",
            "push origin`. It leaves the machine",
            "The agent was told: Commit your work.",
        ] {
            assert!(shown.contains(part), "{part:?} is not in\n{shown}");
        }

        let mut one = stopped(vec![heard_run(1, 2, &["git push"])]);
        let shown = screen(&mut one);
        assert!(shown.contains("1 refused, 1 other "), "{shown}");
        assert!(!shown.contains("run 1"), "there is only one: {shown}");
    }

    #[test]
    fn the_details_say_which_gates_sent_an_agent_back() {
        let run = |sent_back: &[&[&str]]| AgentReport {
            gates_during: Some(GatesDuring {
                hears: HearsGates::Yes,
                sent_back: { sent_back.iter() }
                    .map(|gates| gates.iter().map(|&gate| gate.to_owned()).collect())
                    .collect(),
                no_result: Vec::new(),
            }),
            ..heard_run(1, 1, &[])
        };
        let mut app = stopped(vec![run(&[&["fmt", "lint"], &["fmt"]])]);
        go_down_to(&mut app, "gates before it ended");
        let shown = screen(&mut app);
        let said = "The agent claude: sent back 2 times by fmt, lint; fmt.";
        assert!(shown.contains(said), "{shown}");

        let shown = screen(&mut stopped(vec![heard_run(1, 1, &[])]));
        assert!(!shown.contains("sent back"), "{shown}");
    }

    #[test]
    fn more_refused_operations_than_are_sent_are_counted() {
        let commands: Vec<String> = (1..=LAST_REFUSED).map(|at| format!("push {at}")).collect();
        let commands: Vec<&str> = commands.iter().map(String::as_str).collect();
        let mut run = heard_run(1, 100, &commands);
        let mut all = stopped(vec![run.clone()]);
        press_keys(&mut all, "G");
        assert!(!screen(&mut all).contains("more before these"));
        run.operations.refused += 5;
        let mut app = stopped(vec![run]);

        go_down_to(&mut app, "5 more before these");

        let shown = screen(&mut app);
        assert!(
            shown.contains("Nook refused 5 more before these."),
            "{shown}"
        );
    }

    #[test]
    fn the_row_about_more_refused_operations_is_dim_and_says_which_run_it_is_of() {
        let mut first = heard_run(1, 100, &["git push"]);
        first.operations.refused += 5;
        let mut app = stopped(vec![first, heard_run(2, 1, &[])]);
        // The chosen row is never dim.
        go_down_to(&mut app, "every operation  run 2");

        let buffer = render(&mut app, SIZE.0, SIZE.1);

        let shown = text(&buffer);
        let what = "5 more before these";
        let row = (0..).zip(shown.lines()).find(|(_, row)| row.contains(what));
        let (y, row) = row.unwrap_or_else(|| panic!("{what:?} is not in\n{shown}"));
        let (before, after) = row.split_once(what).unwrap();
        let right = after.split('│').next().unwrap().trim();
        assert_eq!(right, "run 1", "{shown}");
        let x = u16::try_from(width(before)).unwrap();
        assert!(buffer[(x, y)].modifier.contains(Modifier::DIM), "{shown}");
    }

    #[test]
    fn a_long_list_scrolls_and_only_what_is_shown_is_made_into_text() {
        const COUNT: usize = 10_000;
        let mut app = stopped(vec![heard_run(1, COUNT, &[])]);
        let source = app.wanted().and_then(|wanted| wanted.source);
        assert_eq!(source, None, "nothing is read before the list is chosen");
        go_down_to(&mut app, "every operation");
        answer_with(&mut app, &many_operations(COUNT));
        let mut after = |keys: &str| {
            press_keys(&mut app, keys);
            let shown = screen(&mut app);
            let pager = app.details.as_mut().unwrap().pager().unwrap();
            let bytes = pager.doc.take_formatted();
            assert!(bytes < 20_000, "{bytes} after {keys:?}");
            shown
        };

        let shown = after("");
        assert!(shown.contains("read      src/part_1.rs"), "{shown}");
        assert!(shown.contains(&format!("of {COUNT}")), "{shown}");
        assert!(after("lG").contains("src/part_9998.rs"));
        assert!(after("g").contains("src/part_1.rs"));
        assert!(after("/part_5000.rs\n").contains("src/part_5000.rs"));
    }

    #[test]
    fn a_run_without_a_list_says_why_and_never_looks_like_an_agent_that_did_nothing() {
        let mut deleted = heard_run(1, 3, &["git push"]);
        deleted.operations.log = None;
        let cases = [
            (
                unknown_run(1, OperationsSource::NoKind),
                "did  not known",
                "not known, it has no kind",
                "it has no `kind`",
            ),
            (
                unknown_run(1, OperationsSource::NoHook),
                "did  not known",
                "not known, its kind cannot tell",
                "kind cannot report",
            ),
            (
                unknown_run(1, OperationsSource::Unheard),
                "did  not known",
                "not known, its hooks did not run",
                "it did not run",
            ),
            (
                deleted,
                "did  1 refused, ? others",
                "the list is not there",
                "The logs of the task",
            ),
            (
                heard_run(1, 0, &[]),
                "did  0 refused, 0 others",
                "it reported no operation",
                "Nook cannot tell",
            ),
        ];
        for (run, heading, title, why) in cases {
            let mut app = stopped(vec![run]);
            go_down_to(&mut app, title);
            let shown = screen(&mut app);
            for part in [heading, why] {
                assert!(shown.contains(part), "{part:?} is not in\n{shown}");
            }
        }

        let mut not_started = stopped(vec![unknown_run(1, OperationsSource::NotStarted)]);
        assert!(!screen(&mut not_started).contains("what the agent did"));
        // What is known of one run is not the number of all.
        let known = heard_run(2, 4, &[]);
        let runs = vec![unknown_run(1, OperationsSource::NoKind), known.clone()];
        let shown = screen(&mut stopped(runs));
        assert!(shown.contains("0 refused, 4+ others"), "{shown}");
        let mut cut = known;
        cut.operations.log.as_mut().unwrap().is_cut = true;
        let shown = screen(&mut stopped(vec![cut]));
        assert!(shown.contains("0 refused, 4+ others"), "{shown}");
    }

    #[test]
    fn a_list_grows_while_the_agent_works_and_its_end_stays_in_view() {
        let overview = task(11, TaskState::Running, "setup finished", 300);
        let mut results = asked_in(results(&overview), vec![heard_run(1, 0, &[])]);
        results.details.logs[1].ended = false;
        let mut app = app(Scheme::Plain, vec![overview]);
        screen(&mut app);
        open(&mut app, results, &named);
        let chosen = app.wanted().and_then(|wanted| wanted.source);
        let is_log = matches!(chosen, Some(Source::Log { .. }));
        assert!(is_log, "the log of the agent is chosen first: {chosen:?}");
        press_keys(&mut app, "g");
        go_down_to(&mut app, "every operation");
        answer_with(&mut app, "");
        let shown = screen(&mut app);
        assert!(shown.contains("has reported no operation yet."), "{shown}");
        assert!(shown.contains("Nook cannot see what a"), "{shown}");
        let wanted = app.wanted().unwrap();
        assert!(wanted.grows);
        assert_eq!(wanted.counts, Some(1));
        let counted = |project: &str, task: u64, count| {
            Read::Counted(Counted {
                project: name(project),
                task: TaskId::new(task).unwrap(),
                run: 1,
                count: (count, false),
            })
        };
        let project = wanted.project.as_str();
        for of_another in [counted("other", 11, 7), counted(project, 12, 7)] {
            app.read(of_another);
            let shown = screen(&mut app);
            assert!(shown.contains("0 refused, 0 others"), "{shown}");
        }

        let all = many_operations(100);
        let lines: Vec<&str> = all.split_inclusive('\n').collect();
        let mut grow = |keys: &str, from: usize, to: usize| {
            press_keys(&mut app, keys);
            app.read(counted(project, 11, to));
            let more = Piece {
                restarts: false,
                bytes: super::rows(lines[from..to].concat().as_bytes()),
            };
            let reading = app.wanted().unwrap().reading;
            assert_eq!(reading, wanted.reading, "it is not read again");
            let text = Ok([more, Piece::default()]);
            app.read(Read::Text { reading, text });
            screen(&mut app)
        };
        let shown = grow("", 0, 51);
        assert!(shown.contains("0 refused, 51 others"), "{shown}");
        assert!(shown.contains("src/part_51.rs"), "{shown}");
        let shown = grow("", 51, 99);
        assert!(shown.contains("0 refused, 99 others"), "{shown}");
        assert!(shown.contains("src/part_99.rs"), "{shown}");
        // Who scrolled up stays there.
        let shown = grow("lg", 99, 100);
        assert!(shown.contains("src/part_1.rs"), "{shown}");
        assert!(shown.contains("of 100"), "{shown}");

        // Nothing is counted for an agent that has ended.
        let ended = stopped(vec![heard_run(1, 100, &[])]);
        assert_eq!(ended.wanted().unwrap().counts, None);
    }

    /// Checks that nothing in `buffer` controls the terminal, and that the frame of the
    /// window is whole.
    #[track_caller]
    fn assert_whole(app: &App, buffer: &Buffer) {
        for cell in &buffer.content {
            let symbol = cell.symbol();
            assert!(!symbol.chars().any(controls), "{symbol:?}");
            assert!(symbol.graphemes(true).count() <= 1, "{symbol:?}");
        }
        let window = app.hits.window().0;
        for y in window.y + 1..window.bottom() - 1 {
            for x in [window.x, window.right() - 1] {
                let symbol = buffer[(x, y)].symbol();
                assert_eq!(symbol, "┃", "{x}, {y} in\n{}", text(buffer));
            }
        }
    }

    #[test]
    fn no_command_breaks_the_screen_or_takes_more_than_a_row() {
        let evil = "evil\u{1b}[2J\u{1b}]0;title\u{7}\u{202e}reversed\r\n✗ command  fake\t\u{0}";
        let long = "x".repeat(4096);
        let wide = LANGUAGES.map(|(_, text)| text.repeat(40));
        let mut commands = vec![evil, &long];
        commands.extend(wide.iter().map(String::as_str));
        let count = commands.len() + 1;
        let mut lines = String::new();
        for (number, line) in (1..).zip(&commands) {
            lines += &logged(number, command(line), Answer::Allow);
        }
        let after = Operation::Read {
            path: "after.rs".to_owned(),
        };
        lines += &logged(count, after, Answer::Allow);
        let run = heard_run(1, count, &commands);
        for size in [(132, 40), (80, 24), (60, 20)] {
            let overview = task(11, TaskState::Error, "agent: exit code 1", 300);
            let mut app = open_runs(Scheme::Plain, size, &overview, vec![run.clone()]);
            let mut after = |keys: &str| {
                press_keys(&mut app, keys);
                let buffer = render(&mut app, size.0, size.1);
                assert_whole(&app, &buffer);
                text(&buffer)
            };
            // Below what was asked and the reason are the refused ones, then the list.
            assert!(after("gjj").contains("command  evil\\u{1b}[2J"));
            for _ in &commands[1..] {
                after("j");
            }
            after("j");
            answer_with(&mut app, &lines);
            let mut after = |keys: &str| {
                press_keys(&mut app, keys);
                let buffer = render(&mut app, size.0, size.1);
                assert_whole(&app, &buffer);
                text(&buffer)
            };
            assert!(after("").contains("command   evil\\u{1b}[2J"));
            assert!(after("lG").contains("read      after.rs"));
            let pager = app.details.as_mut().unwrap().pager().unwrap();
            let rows = pager.view(40, 40, None).len();
            assert_eq!((pager.doc.len(), rows), (count, count), "each has one row");
        }
    }

    #[test]
    fn a_row_says_what_was_refused_and_that_more_was_left_out() {
        let push = "git push";
        let refused = logged(1, command(push), Answer::Refuse(refusal(push)));
        let edit = Operation::Edit {
            paths: vec!["a.rs".to_owned(), "b.rs".to_owned()],
        };
        let edit = logged(2, edit, Answer::Allow);
        let ended = r#"{"type":"ended","run":1,"at_ms":7,"call":"a","end":"failed"}"#;
        let cut = r#"{"type":"cut","message":"more was left out"}"#;
        let lines = format!("{refused}{ended}\nnot JSON\n{edit}{cut}\n");

        let rows = String::from_utf8(super::rows(lines.as_bytes())).unwrap();

        let expected = "✗ command   git push\n  edit      a.rs, b.rs\n  \
                        There were more, but the list was full.\n";
        assert_eq!(rows, expected);
        let long = logged(1, command(&"検".repeat(4000)), Answer::Allow);
        let row = String::from_utf8(super::rows(long.as_bytes())).unwrap();
        assert_eq!(row.chars().count(), super::MOST_SHOWN + 2, "with … and \\n");
    }
}
