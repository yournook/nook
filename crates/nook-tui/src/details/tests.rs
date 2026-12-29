use std::time::Duration;

use nook_core::activity::Activity;
use nook_core::config::OnFail;
use nook_core::dependency::{Blocker, BlockerStatus};
use nook_core::event::{
    AgentNote, ChangedRepository, Decider, Decision, IssueChange, PushFailed, SignalKind, Subject,
    Verdict,
};
use nook_core::issue::Issue;
use nook_core::issue::known::IssueRef;
use nook_core::limit::GateLimit;
use nook_core::note::{LastMessage, NOTE_LEFT};
use nook_core::pull_request::{PullRequestCheckOutcome, PullRequestState, ReviewVerdict};
use nook_core::status::{AgentReport, CheckReport, StepLog, UnfinishedState};
use nook_core::task::{Task, TaskId, TaskState};
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseEventKind};

use super::{ItemId, Pane, Show};
use crate::app::App;
use crate::fixtures::*;
use crate::parts::control;
use crate::reader::{Piece, Read, Results, Source};
use crate::select::Place;
use crate::theme::Scheme;

const SIZE: (u16, u16) = (132, 40);

fn screen(app: &mut App) -> String {
    text(&render(app, SIZE.0, SIZE.1))
}

/// Opens the only task.
fn opened(overview: Task, results: Results, read: &dyn Fn(&Source) -> [String; 2]) -> App {
    let mut app = app(Scheme::Plain, vec![overview]);
    screen(&mut app);
    open(&mut app, results, read);
    app
}

/// Presses a key, and reads what is chosen then.
fn press_and_read(app: &mut App, code: KeyCode) -> String {
    press(app, code);
    answer(app, &named);
    screen(app)
}

/// The column and the row of `what` on the screen.
fn place(screen: &str, what: &str) -> (u16, u16) {
    let found = screen.lines().zip(0..).find_map(|(line, row)| {
        let (before, _) = line.split_once(what)?;
        Some((u16::try_from(crate::text::width(before)).unwrap(), row))
    });
    found.unwrap_or_else(|| panic!("no {what:?} on:\n{screen}"))
}

#[test]
fn the_signal_of_a_file_shows_its_diff_and_that_of_a_gate_its_log() {
    let (overview, results) = several_signals();
    let mut app = opened(overview, results, &named);

    let first = screen(&mut app);
    assert!(first.contains("file tests/login.rs"), "{first}");
    assert!(first.contains("+the new line"), "{first}");

    press_and_read(&mut app, KeyCode::Char('j'));
    let gate = press_and_read(&mut app, KeyCode::Char('j'));
    assert!(gate.contains("log of lint, standard output"), "{gate}");
    assert!(
        gate.contains("the output in /logs/check-2.stdout"),
        "{gate}"
    );
    let errors = press_and_read(&mut app, KeyCode::Char('e'));
    assert!(
        errors.contains("the output in /logs/check-2.stderr"),
        "{errors}"
    );
}

/// A run of the agent that said `message` and left `note`, if there are any.
fn said(run: u32, message: Option<&str>, left: Option<AgentNote>) -> AgentReport {
    AgentReport {
        last_message: message.map(|text| LastMessage {
            text: text.to_owned(),
            is_cut: false,
        }),
        note: left,
        ..agent_run(run, "claude", "Fix it", "Fix it")
    }
}

#[test]
fn the_note_is_the_first_choice_and_shows_all_of_it() {
    let (overview, results) = with_a_note();
    let mut app = opened(overview, results, &named);

    let shown = screen(&mut app);
    assert!(shown.contains("▸ note left"), "{shown}");
    assert!(shown.contains("╭─ note of the agent ─"), "{shown}");
    assert!(shown.contains("It needs an issue of its own."), "{shown}");
    assert!(shown.contains("and it can be wrong."), "{shown}");
    assert!(shown.contains("1 reason, all looked at"), "{shown}");
    // It is there once, as a reason to look.
    assert!(!shown.contains("the agent left a note "), "{shown}");
}

#[test]
fn a_long_note_keeps_its_beginning_and_a_long_path_its_end() {
    let about = |subject, detail: &str| {
        let signal = nook_core::event::Signal {
            kind: SignalKind::NoteLeft,
            subject: Some(subject),
            detail: detail.to_owned(),
        };
        super::fit_about(&signal, 8).expect("a subject")
    };

    let noted = about(
        Subject::Note { run: 1 },
        &format!("{NOTE_LEFT}abcdefghijkl"),
    );
    assert_eq!(noted, "abcdefg…");
    let path = Subject::File {
        path: "abcdefghijkl".to_owned(),
        line: None,
    };
    assert_eq!(about(path, ""), "…fghijkl");
}

/// The project and what changed there can be read in every width.
#[test]
fn what_changed_in_another_repository_is_named_as_far_as_there_is_room() {
    let about = |label: &str, changed: &[&str], more, room| {
        let repo = ChangedRepository {
            run: 1,
            project: "api".parse().unwrap(),
            label: label.to_owned(),
            changed: changed.iter().map(|&name| name.to_owned()).collect(),
            more,
            is_complete: !changed.is_empty(),
        };
        let signal = nook_core::event::Signal {
            kind: SignalKind::OtherRepositoryChanged,
            subject: Some(Subject::Repository(repo)),
            detail: "not this".to_owned(),
        };
        let text = super::fit_about(&signal, room).expect("a subject");
        assert!(crate::text::width(&text) <= room, "{text}");
        text
    };
    let all = ["branch main", "src/a.rs", "b"];
    assert_eq!(about("api", &all, 0, 29), "api: branch main, src/a.rs, b");
    assert_eq!(about("api", &all, 0, 28), "api: branch main and 2 more");
    assert_eq!(about("api", &all, 3, 27), "api: branch main and 5 more");
    let two = "api: branch main, src/a.rs and 4 more";
    assert_eq!(about("api", &all, 3, 37), two);
    // The end of a path matters most, and how many others there are is not lost.
    let path = ["src/authentication/session.rs", "b"];
    let cut = "api: …session.rs and 1 more";
    assert_eq!(about("api", &path, 0, 27), cut);
    let long = "a-project-with-a-long-name";
    let cut = "a-project-with-a-lo…: …ion.rs and 1 more";
    assert_eq!(about(long, &path, 0, 40), cut);
    assert_eq!(about("api", &[], 0, 40), "api: not known what changed");
    assert_eq!(about("api", &[], 0, 12), "api: not kn…");
    for room in 0..30 {
        about(long, &path, 0, room);
    }
}

#[test]
fn another_repository_that_changed_is_a_reason_of_its_own_that_shows_all_of_it() {
    let (overview, results) = with_changed_repositories();
    let mut app = opened(overview, results, &named);

    let shown = screen(&mut app);
    assert!(shown.contains("▸ other repository changed"), "{shown}");
    assert!(shown.contains("   api: branch main"), "{shown}");
    assert!(shown.contains("   web: …"), "{shown}");
    assert!(shown.contains(", rest unknown"), "{shown}");
    let row = { shown.lines() }.find(|line| line.contains("▸ other repository"));
    // The row of the kind does not repeat the line below it.
    assert!(!row.unwrap().contains("changed  the clone"), "{shown}");
    assert!(shown.contains("undid nothing"), "{shown}");
}

#[test]
fn tests_that_moved_are_one_reason_that_shows_each_of_them() {
    let (overview, mut results) = several_signals();
    results.details.signals = vec![moved_tests()];
    let mut app = opened(overview, results, &named);

    let shown = screen(&mut app);
    for says in [
        "▸ test weakened",
        "╭─ moved tests ─",
        "adds from src/store.rs:12 to src/add.rs:8",
        "reads from src/store.rs:20 to src/read.rs:8",
    ] {
        assert!(shown.contains(says), "no {says:?} on:\n{shown}");
    }
    // The row of the kind does not repeat the line below it.
    let row = shown.lines().find(|line| line.contains("▸ test weakened"));
    assert!(!row.unwrap().contains("2 tests"), "{shown}");
    let below = shown
        .lines()
        .any(|line| line.contains("   2 tests moved to"));
    assert!(below, "{shown}");

    press(&mut app, KeyCode::Char('a'));
    let shown = screen(&mut app);
    assert!(shown.contains("test weakened  2 tests moved to"), "{shown}");
}

#[test]
fn branches_that_changed_are_one_reason_that_shows_each_of_them() {
    let (overview, mut results) = several_signals();
    results.details.signals = vec![changed_refs()];
    let mut app = opened(overview, results, &named);

    let shown = screen(&mut app);
    for says in [
        "▸ ref changed",
        "╭─ changed branches and tags ─",
        "refs/heads/a was created at c0ffee",
        "refs/heads/b was deleted at ba5e",
    ] {
        assert!(shown.contains(says), "no {says:?} on:\n{shown}");
    }
    // The row of the kind does not repeat the line below it.
    let row = shown.lines().find(|line| line.contains("▸ ref changed"));
    assert!(!row.unwrap().contains("2 branches"), "{shown}");
    let below = { shown.lines() }.any(|line| line.contains("   2 branches or tags"));
    assert!(below, "{shown}");

    press(&mut app, KeyCode::Char('a'));
    let shown = screen(&mut app);
    assert!(shown.contains("ref changed  2 branches or tags"), "{shown}");
}

#[test]
fn a_focused_test_is_on_the_card_and_in_the_details() {
    let (overview, results) = with_a_focused_test();
    let mut app = app(Scheme::Plain, vec![overview]);
    screen(&mut app);
    give_results(&mut app, results.clone());
    let shown = screen(&mut app);
    for says in [
        "every check passed, but only foc…",
        "● test focused cart/cart_test.go:33",
    ] {
        assert!(shown.contains(says), "no {says:?} on:\n{shown}");
    }

    open(&mut app, results, &named);
    let shown = screen(&mut app);
    for says in ["▸ test focused", "only focused tests run, because \"Cart::"] {
        assert!(shown.contains(says), "no {says:?} on:\n{shown}");
    }
}

#[test]
fn approving_a_note_says_that_it_was_read() {
    let (overview, results) = with_a_note();
    let mut app = opened(overview, results.clone(), &named);
    press(&mut app, KeyCode::Char('a'));
    let read = "This says that you have read the note of the agent.";
    let shown = screen(&mut app);
    assert!(shown.contains(read), "{shown}");
    assert!(
        shown.contains("note left  A retry can hang in the mailer"),
        "{shown}"
    );

    let (other, results) = several_signals();
    let mut app = opened(other, results, &named);
    press(&mut app, KeyCode::Char('a'));
    let shown = screen(&mut app);
    assert!(shown.contains("Approve task 18"), "{shown}");
    assert!(!shown.contains(read), "{shown}");
}

#[test]
fn the_last_message_of_every_run_can_be_read_the_last_one_first() {
    let overview = task(1, TaskState::Passed, "every check passed", 60);
    let runs = vec![
        said(1, Some("It said one."), None),
        // It printed nothing, or its log was deleted.
        said(2, None, None),
        said(3, Some("It said three."), None),
    ];
    let results = asked_in(results(&overview), runs);
    let mut app = opened(overview.clone(), results, &named);
    let shown = screen(&mut app);
    let (_, last) = place(&shown, "last message  run 3");
    let first = place(&shown, "last message  run 1");
    assert!(last < first.1, "{shown}");
    assert!(!shown.contains("last message  run 2"), "{shown}");
    assert!(!shown.contains("the agent left a note"), "{shown}");

    click(&mut app, first);
    let shown = screen(&mut app);
    assert!(shown.contains("It said one."), "{shown}");
    assert!(!shown.contains("printed more"), "{shown}");

    // The only run needs no number, and a message can be the end of more.
    let mut only = said(1, Some("The end."), None);
    only.last_message.as_mut().unwrap().is_cut = true;
    let results = asked_in(crate::fixtures::results(&overview), vec![only]);
    let mut app = opened(overview, results, &named);
    let shown = screen(&mut app);
    assert!(!shown.contains("last message  run"), "{shown}");
    click(&mut app, place(&shown, "last message"));
    let shown = screen(&mut app);
    assert!(shown.contains("The agent printed more before"), "{shown}");
}

#[test]
fn a_gate_with_a_limit_of_the_user_says_so_whether_it_finished_or_not() {
    let limit = Duration::from_mins(90);
    let (overview, _) = did_not_finish();
    let mut finished = checked(results(&overview), "mutants", 0, OnFail::Fail);
    finished.details.checks[0].result.timeout = limit;
    let stopped = timed_out(results(&overview), "slow", limit);
    for (name, mut results, row) in [
        ("mutants", finished, "mutants  with your limit 90m"),
        ("slow", stopped, "slow  did not finish in 90m, your limit"),
    ] {
        results.details.limits = vec![GateLimit {
            name: name.to_owned(),
            timeout: limit,
        }];
        let mut app = opened(overview.clone(), results, &named);
        // The list has the whole width here, and so room for the whole row.
        let shown = text(&render(&mut app, 80, 40));
        assert!(shown.contains(row), "no {row:?} on:\n{shown}");
    }
}

#[test]
fn the_issue_from_a_note_that_is_a_signal_is_beside_it() {
    let (overview, mut results) = with_a_note();
    results.details.agent_runs[0].issue = Some(nook_core::event::NoteIssue {
        number: 61,
        url: "https://github.com/yournook/app/issues/61".to_owned(),
    });
    let mut app = opened(overview, results, &named);
    let shown = screen(&mut app);
    let row = shown.lines().find(|row| row.contains("note left")).unwrap();
    assert!(row.contains("issue #61"), "{shown}");
}

#[test]
fn a_note_that_is_no_signal_is_shown_too_and_says_what_is_wrong_with_it() {
    let overview = Task {
        note: Some("look".to_owned()),
        ..task(1, TaskState::Failed, "test: exit code 1", 60)
    };
    let cut = AgentNote {
        is_cut: true,
        is_complete: false,
        ..note("look here\nand there")
    };
    let runs = vec![
        said(1, None, Some(note("the old one"))),
        said(2, None, Some(cut)),
    ];
    let results = asked_in(results(&overview), runs);
    let mut app = opened(overview, results, &named);

    let shown = screen(&mut app);
    assert!(shown.contains("✗ failed  note · test"), "{shown}");
    let (_, heading) = place(&shown, "the agent left a note");
    let last = place(&shown, "look here");
    let (_, first) = place(&shown, "the old one");
    assert!(heading < last.1 && last.1 < first, "{shown}");
    for (text, run) in [("look here", "run 2"), ("the old one", "run 1")] {
        let row = shown.lines().find(|row| row.contains(text)).unwrap();
        assert!(row.contains(run), "{row}");
    }
    click(&mut app, last);
    let shown = screen(&mut app);
    assert!(shown.contains("note of the agent  run 2"), "{shown}");
    for text in ["and there", "its beginning or end", "cut here"] {
        assert!(shown.contains(text), "{text:?} is not on\n{shown}");
    }
}

#[test]
fn what_an_agent_says_cannot_change_the_screen() {
    let evil = "evil\u{1b}[2J\u{1b}]0;title\u{7}\u{202e}reversed\u{2066}\r\n\u{0}\u{9b}31m";
    let (mut overview, mut results) = with_a_note();
    overview.note = Some(evil.to_owned());
    overview.reason = format!("every check passed, but {NOTE_LEFT}{evil}");
    results.details.task = overview.clone().into();
    results.details.agent_runs = vec![said(1, Some(evil), Some(note(evil)))];
    results.details.signals[0].detail = format!("{NOTE_LEFT}{evil}");
    for size in [(132, 40), (80, 24), (60, 20)] {
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        let check = |app: &mut App| {
            let buffer = render(app, size.0, size.1);
            for cell in &buffer.content {
                let symbol = cell.symbol();
                assert!(!symbol.chars().any(controls), "{symbol:?}");
            }
            let shown = text(&buffer);
            assert!(shown.contains("evil\\u{1b}[2J"), "{shown}");
        };
        check(&mut app);
        open(&mut app, results.clone(), &named);
        check(&mut app);
        press_keys(&mut app, "a");
        check(&mut app);
        press(&mut app, KeyCode::Esc);
        press_keys(&mut app, "j");
        check(&mut app);
    }
}

#[test]
fn what_was_written_in_sentences_is_broken_between_words_in_120_and_80_columns() {
    const SAID: &str = "If the server closes the connection while send() waits, the loop \
                        in src/mailer.rs never ends. I did not change it, because the task \
                        is about the logger, and a retry needs an issue of its own.";
    let (mut overview, mut results) = with_a_note();
    overview.pull_request = Some(crate::fixtures::pull_request(11));
    let status = with_comment(github(), "mika", Some(("src/mailer.rs", 12)), SAID);
    overview.pull_request_status = Some(status.clone());
    let details = &mut results.details;
    details.pull_request.clone_from(&overview.pull_request);
    details.pull_request_status = Some(status);
    details.prompt = Some(SAID.to_owned());
    details.agent_runs[0].prompt = Some(SAID.to_owned());
    details.issue = Some(Issue {
        body: SAID.to_owned(),
        ..crate::fixtures::issue(52)
    });
    details.decision = Some(Decision {
        by: Decider::User,
        commit: "c0de".to_owned(),
        verdict: Verdict::Rejected {
            reason: SAID.to_owned(),
        },
    });
    details.agent_runs[0].last_message = Some(LastMessage {
        text: format!("Done.\n\n{SAID}"),
        is_cut: false,
    });
    for (columns, rows) in [(120, 34), (80, 24)] {
        let mut app = opened(overview.clone(), results.clone(), &named);
        let mut broken = Vec::new();
        let count = app.details.as_ref().unwrap().items().count();
        for at in 0..count {
            app.details.as_mut().unwrap().choose(at);
            app.settle_details();
            render(&mut app, columns, rows);
            let item = app.details.as_ref().unwrap().current().unwrap();
            if matches!(item.show, Show::Read(_)) {
                continue;
            }
            let id = item.id.clone();
            let body = app.hits.text(Place::Text).unwrap();
            let width = usize::from(body.width);
            let pager = app.details.as_mut().unwrap().pager().unwrap();
            pager.go_to_start();
            let shown = pager.view(width, 10_000, None);
            for line in 0..pager.doc.len() {
                let rows: Vec<_> = shown.iter().filter(|row| row.line == line).collect();
                let cells = pager.doc.cells(line);
                let mut ends: Vec<usize> = rows.iter().skip(1).map(|row| row.from).collect();
                ends.push(cells.len());
                let whole: Vec<String> = { rows.iter().zip(ends) }
                    .map(|(row, end)| cells[row.from..end].concat())
                    .collect();
                for (row, whole) in rows.iter().zip(&whole) {
                    assert_eq!(row.text, crate::text::fit_row(whole, width), "{id:?}");
                }
                crate::fixtures::assert_between_words(&whole, width);
                if whole.len() > 1 {
                    broken.push(id.clone());
                }
            }
        }
        let note = |id: &ItemId| matches!(id, ItemId::Signal(_));
        assert!(broken.iter().any(note), "in {columns}: {broken:?}");
        for id in [
            ItemId::Asked,
            ItemId::PullRequest,
            ItemId::Decision,
            ItemId::Message(1),
        ] {
            assert!(broken.contains(&id), "{id:?} in {columns}: {broken:?}");
        }
    }
}

#[test]
fn a_note_in_any_language_keeps_its_width() {
    for (language, line) in LANGUAGES {
        let (mut overview, mut results) = with_a_note();
        overview.note = Some(line.to_owned());
        results.details.agent_runs = vec![said(1, Some(line), Some(note(line)))];
        results.details.signals[0].detail = format!("{NOTE_LEFT}{line}");
        let mut app = opened(overview, results, &named);
        for size in [(80, 24), SIZE] {
            let shown = text(&render(&mut app, size.0, size.1));
            // The right edge of the frame is in the same column in every row.
            let edges: Vec<usize> = shown
                .lines()
                .filter(|line| line.contains('┃'))
                .map(|line| crate::text::width(&line[..line.rfind('┃').unwrap()]))
                .collect();
            assert!(edges.len() > 5, "{shown}");
            assert!(
                edges.iter().all(|edge| *edge == edges[0]),
                "{language}:\n{shown}"
            );
        }
    }
}

#[test]
fn looking_at_every_signal_leaves_none_that_was_not_looked_at() {
    let (overview, results) = several_signals();
    let mut app = opened(overview, results.clone(), &named);
    let mut seen = vec![screen(&mut app)];
    for _ in 0..3 {
        seen.push(press_and_read(&mut app, KeyCode::Char('j')));
    }
    for (screen, left) in seen.iter().zip(["3 not", "2 not", "1 not", "all"]) {
        let expected = format!("4 reasons, {left} looked at");
        assert!(screen.contains(&expected), "{screen}");
    }

    // Closing it forgets nothing.
    press(&mut app, KeyCode::Char('q'));
    open(&mut app, results.clone(), &named);
    assert!(screen(&mut app).contains("all looked at"));

    // Another commit has to be looked at again.
    let mut again = results;
    again.details.commit = Some("another".to_owned());
    give_results(&mut app, again);
    answer(&mut app, &named);
    assert!(screen(&mut app).contains("4 reasons, 3 not looked at"));
}

#[test]
fn a_signal_whose_evidence_is_not_shown_was_not_looked_at() {
    let (overview, results) = several_signals();
    let mut app = app(Scheme::Plain, vec![overview]);
    screen(&mut app);
    app.open_details();
    app.settle_details();
    give_results(&mut app, results);
    assert!(screen(&mut app).contains("4 reasons, 4 not looked at"));

    let reading = app.wanted().unwrap().reading;
    app.read(Read::Text {
        reading,
        text: Err("git has ended".to_owned()),
    });

    let screen = screen(&mut app);
    assert!(
        screen.contains("Could not read it: git has ended"),
        "{screen}"
    );
    assert!(screen.contains("4 reasons, 4 not looked at"), "{screen}");
}

#[test]
fn a_text_that_arrives_after_another_was_chosen_is_not_shown() {
    let (overview, results) = several_signals();
    let mut app = opened(overview, results, &named);
    let old = app.wanted().unwrap().reading;
    press(&mut app, KeyCode::Char('j'));

    app.read(Read::Text {
        reading: old,
        text: Ok([
            Piece {
                restarts: false,
                bytes: b"the late text".to_vec(),
            },
            Piece::default(),
        ]),
    });

    let screen = screen(&mut app);
    assert!(screen.contains("Reading…"), "{screen}");
    assert!(!screen.contains("the late text"), "{screen}");
}

#[test]
fn a_commit_shows_only_what_it_changed() {
    let overview = task(1, TaskState::Passed, "all checks passed", 60);
    let messages = ["Add a", "Change b", "Drop c"];
    let results = changed(results(&overview), &messages, &[("a", Some((1, 0)))]);
    let mut app = opened(overview, results.clone(), &named);
    for message in messages {
        let at = place(&screen(&mut app), message);
        click(&mut app, at);
        answer(&mut app, &named);
        let shown = screen(&mut app);
        for other in messages {
            // In the list, and in the text if it is the chosen one.
            let times = 1 + usize::from(other == message);
            assert_eq!(shown.matches(other).count(), times, "{message}: {shown}");
        }
    }
}

#[test]
fn drawing_a_long_diff_or_log_reads_no_more_than_the_screen_shows() {
    let long = |source: &Source| match source {
        Source::File { .. } => ["+a line of the diff\n".repeat(100_000), String::new()],
        _ => ["a line of the log\n".repeat(100_000), String::new()],
    };
    let (overview, results) = several_signals();
    let mut app = opened(overview, results, &long);
    // Two screens of lines for each drawing and each key.
    let limit = 2 * 2 * 40 * 20;
    for of in ["diff", "log"] {
        app.details
            .as_mut()
            .unwrap()
            .pager()
            .unwrap()
            .doc
            .take_formatted();
        for code in ['l', 'G', 'k', 'g', 'j', 'h'] {
            press(&mut app, KeyCode::Char(code));
            let screen = screen(&mut app);
            assert!(screen.contains(&format!("a line of the {of}")), "{screen}");
            assert!(screen.contains(" of 100000"), "{screen}");
            let pager = app.details.as_mut().unwrap().pager().unwrap();
            let formatted = pager.doc.take_formatted();
            assert!(formatted <= limit, "{of}, {code}: {formatted} bytes");
        }
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Char('j'));
        answer(&mut app, &long);
    }
}

#[test]
fn escape_sequences_and_bytes_that_are_no_text_leave_the_screen_intact() {
    let overview = Task {
        prompt: Some("\u{1b}[2Jclear \u{202e}it".to_owned()),
        ..task(1, TaskState::Failed, "\u{1b}]0;title\u{7}", 60)
    };
    let results = crate::fixtures::checked(
        results(&overview),
        "test",
        1,
        nook_core::config::OnFail::Fail,
    );
    let mut app = opened(overview, results, &|_| [String::new(), String::new()]);
    let before = screen(&mut app);
    let reading = app.wanted().unwrap().reading;
    let bytes = b"\x1b[31mred\x1b[0m\x1b[2J\x1b[1;1H\r\xff\xfe\x00\tafter\x07\n".to_vec();
    app.read(Read::Text {
        reading,
        text: Ok([
            Piece {
                restarts: false,
                bytes,
            },
            Piece::default(),
        ]),
    });

    let after = screen(&mut app);
    assert!(after.contains("red"), "{after}");
    assert!(after.contains("after"), "{after}");
    assert!(!after.chars().any(|char| char.is_control() && char != '\n'));
    // Only the rows of the text are others than before.
    let others = before.lines().zip(after.lines()).filter(|(a, b)| a != b);
    assert!(others.count() <= 2, "{after}");
}

#[test]
fn a_binary_file_a_deleted_file_and_no_change_at_all_are_said_in_words() {
    let overview = task(1, TaskState::Passed, "all checks passed", 60);
    let files = [("logo.png", None), ("old.rs", Some((0, 9)))];
    let with_files = changed(results(&overview), &["Change them"], &files);
    let read = |source: &Source| {
        let Source::File { path, .. } = source else {
            return named(source);
        };
        let what = match &**path {
            "logo.png" => "Binary files a/logo.png and b/logo.png differ",
            _ => "deleted file mode 100644\n@@ -1,9 +0,0 @@\n-fn old() {}",
        };
        [format!("file {path}\n{what}\n"), String::new()]
    };
    let mut app = opened(overview.clone(), with_files, &read);
    press(&mut app, KeyCode::Char('G'));
    for (name, count, text) in [
        ("logo.png", "binary", "Binary files"),
        ("old.rs", "+0 -9", "deleted file mode"),
    ] {
        let at = place(&screen(&mut app), name);
        click(&mut app, at);
        answer(&mut app, &read);
        let screen = screen(&mut app);
        assert!(screen.contains(count), "{screen}");
        assert!(screen.contains(text), "{screen}");
    }

    let nothing = changed(results(&overview), &[], &[]);
    let mut app = opened(overview, nothing, &named);
    let screen = screen(&mut app);
    assert!(screen.contains("changes  none"), "{screen}");
    assert!(screen.contains("commits  none"), "{screen}");
}

#[test]
fn a_signal_without_evidence_shows_what_it_says() {
    let overview = task(1, TaskState::NeedsReview, "nothing changed", 60);
    let mut results = results(&overview);
    let gone = Subject::Check {
        name: "gone".to_owned(),
    };
    results.details.signals = vec![
        signal(SignalKind::NothingChanged, None, "The task changed nothing"),
        signal(SignalKind::GateNotPassed, Some(gone), "gone: exit code 1"),
    ];
    let mut app = opened(overview, results, &named);

    assert!(screen(&mut app).contains("The task changed nothing"));
    press(&mut app, KeyCode::Char('j'));
    assert!(screen(&mut app).contains("gone: exit code 1"));
}

#[test]
fn a_conversation_goes_on_with_the_gates_until_it_waits_for_the_user() {
    let mut overview = waits_for_the_user(1);
    overview.activity = None;
    let mut app = opened(overview.clone(), results(&overview), &named);
    let talks = screen(&mut app);
    assert!(talks.contains("talking with you"), "{talks}");
    assert!(talks.contains("next: the gates"), "{talks}");

    // No event says that it waits, or that it goes on, so the details are read again then.
    let mut is_read_again = |waits| {
        let before = app.wanted().unwrap().revision;
        act(&mut app, 1, 240, waits);
        app.wanted().unwrap().revision != before
    };
    assert!(is_read_again(true));
    assert!(!is_read_again(true));
    assert!(is_read_again(false));
    assert!(!is_read_again(false));
    assert!(is_read_again(true));
    let waiting = app.spaces.shown().live.task(overview.id).unwrap().clone();
    give_results(&mut app, results(&waiting));
    let waits = screen(&mut app);
    assert!(waits.contains("waits for you  quiet 4m"), "{waits}");
    let next = "i shows the agent, so that you can answer it";
    assert!(waits.contains(next), "{waits}");
    // Another task that waits is none of its business.
    let before = app.wanted().unwrap().revision;
    act(&mut app, 2, 240, false);
    assert_eq!(app.wanted().unwrap().revision, before);
}

#[test]
fn an_agent_that_solves_a_conflict_before_the_gates_says_with_what() {
    let shown = |from| {
        let overview = Task {
            previous_state: Some(from),
            ..conflicting_with_base(TaskState::Running)
        };
        screen(&mut opened(overview.clone(), results(&overview), &named))
    };
    let solves = shown(TaskState::Verifying);
    let says = "working  the agent solves the conflict with main";
    assert!(solves.contains(says), "{solves}");
    let works = shown(TaskState::Preparing);
    assert!(works.contains("working  the agent works"), "{works}");
}

#[test]
fn a_log_is_followed_while_its_step_runs_until_the_user_scrolls_up() {
    let overview = task(1, TaskState::Running, "setup finished", 60);
    let running = |ended| {
        let mut results = results(&overview);
        results.details.logs = vec![log("setup", "setup", true), log("agent", "agent", ended)];
        results
    };
    let lines = |from: u32, to: u32| {
        let lines = (from..to).map(|number| format!("line {number}.\n"));
        [lines.collect::<String>(), String::new()]
    };
    let mut app = opened(overview.clone(), running(false), &|_| lines(0, 100));
    assert!(app.wanted().unwrap().grows);
    assert!(screen(&mut app).contains("line 99."));

    answer(&mut app, &|_| lines(100, 200));
    assert!(screen(&mut app).contains("line 199."));

    press(&mut app, KeyCode::Char('l'));
    press(&mut app, KeyCode::Char('k'));
    let before = screen(&mut app);
    answer(&mut app, &|_| lines(200, 300));
    let after = screen(&mut app);
    assert!(before.contains("line 198.") && !before.contains("line 199."));
    assert!(after.contains("line 198.") && !after.contains("line 199."));

    // The end of the step changes what is wanted, but not the place.
    let reading = app.wanted().unwrap().reading;
    let ended = running(true).details;
    give_results(
        &mut app,
        Results {
            details: ended,
            commits: Ok(Vec::new()),
            running_gate: None,
        },
    );
    press(&mut app, KeyCode::Char('h'));
    let wanted = app.wanted().unwrap();
    assert!(!wanted.grows || wanted.reading != reading);
}

#[test]
fn after_a_retry_the_logs_of_the_agent_say_which_run_they_are_of() {
    let (overview, mut results) = several_signals();
    results.details.runs = 2;
    results.details.logs.push(StepLog {
        run: 2,
        ..log("run-2/agent", "agent", true)
    });

    let mut app = opened(overview, results, &named);

    assert!(screen(&mut app).contains("agent  run 2"));
}

#[test]
fn the_teardown_is_among_the_logs_and_is_no_gate() {
    let overview = task(1, TaskState::Error, "the agent did not start", 60);
    let mut results = results(&overview);
    results.details.checks.clear();
    results.details.logs = vec![log("teardown", "teardown", false)];

    let shown = screen(&mut opened(overview, results, &named));

    // It is the end of a row only in the list. Above that, it is what there is to look at.
    let rows: Vec<_> = shown.lines().collect();
    let logs = rows.iter().position(|row| row.contains("│ logs ")).unwrap();
    assert!(rows[logs + 1].contains(" teardown "), "{shown}");
    assert!(!shown.contains("│ gates"), "{shown}");
}

#[test]
fn the_log_of_a_step_has_its_name_as_heading_and_a_mark_until_the_step_ended() {
    let overview = task(1, TaskState::Running, "setup finished", 60);
    let mut results = results(&overview);
    results.details.runs = 2;
    results.details.logs = vec![
        log("agent", "agent", true),
        StepLog {
            run: 2,
            ..log("run-2/setup", "setup", true)
        },
        StepLog {
            run: 2,
            ..log("run-2/agent", "agent", false)
        },
    ];
    let mut app = opened(overview, results, &named);

    // The `▸` of a row says that it is chosen, the mark after it that the step runs.
    let running = screen(&mut app);
    assert!(running.contains("▸ ⠋ agent  run 2 "), "{running}");
    assert!(running.contains(" log of agent  run 2, "), "{running}");

    let ended = press_and_read(&mut app, KeyCode::Char('k'));
    assert!(ended.contains("▸ setup  run 2 "), "{ended}");
    assert!(!ended.contains("▸ ⠋"), "{ended}");
    assert!(ended.contains("  ⠋ agent  run 2 "), "{ended}");
    assert!(ended.contains(" log of setup  run 2, "), "{ended}");

    let first = press_and_read(&mut app, KeyCode::Char('k'));
    assert!(first.contains("▸ agent   "), "{first}");
    assert!(!first.contains("▸ ⠋"), "{first}");
    assert!(first.contains(" log of agent, "), "{first}");
}

#[test]
fn after_a_recheck_the_signal_shows_the_log_of_the_last_run() {
    let (overview, first) = several_signals();
    let mut again = first.clone();
    again.details.runs = 2;
    for check in first.details.checks {
        let step = format!("run-2/{}", check.step);
        again.details.logs.push(StepLog {
            run: 2,
            ..log(&step, &check.result.name, true)
        });
        again.details.checks.push(CheckReport {
            step,
            run: 2,
            ..check
        });
    }
    let lint = Subject::Check {
        name: "lint".to_owned(),
    };
    again.details.signals = vec![signal(
        SignalKind::ResultChanged,
        Some(lint),
        "lint: passed before, exit code 1 now",
    )];
    let mut app = opened(overview, again, &named);

    let shown = screen(&mut app);
    assert!(shown.contains("/logs/run-2/check-2.stdout"), "{shown}");
    let (_, last) = place(&shown, "gates  run 2 of 2");
    let (_, earlier) = place(&shown, "gates  run 1 of 2");
    assert!(last < earlier, "{shown}");
}

/// The marks and the names of the gates in the list, from the top to the bottom.
fn listed<'a>(shown: &str, gates: &[&'a str]) -> Vec<&'a str> {
    let mut found: Vec<_> = { gates.iter() }
        .filter(|gate| shown.contains(**gate))
        .map(|gate| (place(shown, gate).1, *gate))
        .collect();
    found.sort_unstable();
    found.into_iter().map(|(_, gate)| gate).collect()
}

#[test]
fn a_gate_that_has_not_run_yet_is_listed_and_keeps_the_choice_when_it_starts() {
    let (overview, results) = third_gate_runs();
    let mut app = opened(overview, results.clone(), &named);
    let shown = screen(&mut app);
    let gates = ["✓ format", "✓ lint", "⠋ test", "· mutants"];
    assert_eq!(listed(&shown, &gates), gates, "{shown}");
    assert!(!shown.contains("did not run"), "{shown}");

    press(&mut app, KeyCode::Char('j'));
    let shown = screen(&mut app);
    assert!(shown.contains("▸ · mutants"), "{shown}");
    assert!(shown.contains("It has not run yet."), "{shown}");

    // Now it runs, and its log is shown.
    put(&mut app, verifying(19, (4, 4, "mutants"), 1));
    let mut results = checked(results, "test", 0, OnFail::Fail);
    results.details.logs.retain(|log| log.step != "check-3");
    results.details.logs.push(log("check-3", "test", true));
    results.details.logs.push(log("check-4", "mutants", false));
    let results = unfinished(results, &[("mutants", UnfinishedState::Running)]);
    give_results(&mut app, results);
    answer(&mut app, &named);
    let shown = screen(&mut app);
    assert!(shown.contains("/logs/check-4.stdout"), "{shown}");
    assert!(!shown.contains("It has not run yet."), "{shown}");
    assert!(!shown.contains("· mutants"), "{shown}");
}

#[test]
fn a_gate_that_did_not_run_says_so_in_the_list_and_when_it_is_chosen() {
    let (overview, results) = second_gate_failed();
    let mut app = opened(overview, results, &named);
    let shown = screen(&mut app);
    let gates = ["✓ format", "✗ lint", "- mutants", "- coverage"];
    assert_eq!(listed(&shown, &gates), gates, "{shown}");
    for gate in ["- mutants", "- coverage"] {
        let row = shown.lines().find(|row| row.contains(gate)).unwrap();
        assert!(row.contains("  did not run"), "{row}");
    }

    click(&mut app, place(&shown, "- mutants"));
    let shown = screen(&mut app);
    assert!(shown.contains("It did not run."), "{shown}");
    assert!(!shown.contains("It has not run yet."), "{shown}");
}

#[test]
fn the_gates_that_have_not_run_are_listed_with_those_of_their_run() {
    let (mut overview, mut results) = second_gate_failed();
    overview.state = TaskState::Verifying;
    results.details.task.state = TaskState::Verifying;
    let old = results.details.unfinished_checks.clone();
    results.details.runs = 2;
    let mut results = unfinished(results, &[("fresh", UnfinishedState::ToCome)]);
    results.details.unfinished_checks.extend(old);
    let mut app = opened(overview, results, &named);

    let shown = screen(&mut app);

    let rows = [
        "gates  run 2 of 2",
        "· fresh",
        "gates  run 1 of 2",
        "✗ lint",
        "- mutants",
    ];
    assert_eq!(listed(&shown, &rows), rows, "{shown}");
    assert_eq!(shown.matches("- mutants").count(), 1, "{shown}");
    assert_eq!(shown.matches("· fresh").count(), 1, "{shown}");
}

#[test]
fn the_signals_of_another_run_have_to_be_looked_at_again() {
    let (overview, mut results) = several_signals();
    let mut app = opened(overview, results.clone(), &named);
    press_and_read(&mut app, KeyCode::Char('j'));
    assert!(screen(&mut app).contains("2 not looked at"));

    results.details.runs = 2;
    give_results(&mut app, results);

    assert!(screen(&mut app).contains("3 not looked at"));
}

#[test]
fn q_goes_one_step_back_and_the_cross_and_a_click_outside_close() {
    let (overview, results) = several_signals();
    let mut app = opened(overview, results.clone(), &named);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.details.as_ref().unwrap().pane, Pane::Text);
    press(&mut app, KeyCode::Char('q'));
    assert_eq!(app.details.as_ref().unwrap().pane, Pane::List);
    press(&mut app, KeyCode::Char('q'));
    assert!(app.details.is_none());
    assert_eq!(app.bottom, crate::app::Bottom::Keys);

    for size in [(80, 24), SIZE] {
        for at in [None, Some((0, 5))] {
            open(&mut app, results.clone(), &named);
            let shown = text(&render(&mut app, size.0, size.1));
            click(&mut app, at.unwrap_or_else(|| place(&shown, "✕")));
            assert!(app.details.is_none(), "{size:?} {at:?}");
        }
    }
}

#[test]
fn a_click_on_the_chosen_card_opens_it_and_the_wheel_moves_what_it_is_over() {
    let (overview, results) = several_signals();
    let long = |_: &Source| ["a line\n".repeat(500), String::new()];
    let mut app = app(Scheme::Plain, vec![overview]);
    let at = place(&screen(&mut app), "? 18");
    click(&mut app, at);
    assert!(app.details.is_some());
    give_results(&mut app, results);
    answer(&mut app, &long);

    let shown = screen(&mut app);
    mouse(
        &mut app,
        MouseEventKind::ScrollDown,
        place(&shown, "a line"),
    );
    let scrolled = screen(&mut app);
    assert!(scrolled.contains(" 4-"), "{scrolled}");
    mouse(
        &mut app,
        MouseEventKind::ScrollDown,
        place(&shown, "look at"),
    );
    answer(&mut app, &long);
    assert!(screen(&mut app).contains("2 not looked at"));
}

#[test]
fn tab_opens_the_next_task_that_needs_the_user() {
    let (overview, results) = several_signals();
    let other = task(3, TaskState::Failed, "test: exit code 1", 60);
    let mut app = app(Scheme::Plain, vec![overview.clone(), other.clone()]);
    screen(&mut app);
    app.spaces.shown_mut().select(overview.id);
    open(&mut app, results, &named);

    press(&mut app, KeyCode::Tab);

    assert_eq!(app.details.as_ref().unwrap().task, other.id);
    assert_eq!(app.wanted().unwrap().task, other.id);
    press(&mut app, KeyCode::BackTab);
    assert_eq!(app.wanted().unwrap().task, overview.id);
}

#[test]
fn the_end_of_a_long_file_name_can_be_read_on_a_small_screen() {
    let path = format!("{}the_name_at_the_end.rs", "a_long_directory/".repeat(8));
    let overview = task(1, TaskState::NeedsReview, "protected", 60);
    let mut results = changed(results(&overview), &["One"], &[(&path, Some((1, 1)))]);
    let subject = Some(crate::fixtures::file(&path));
    results.details.signals = vec![signal(
        SignalKind::ProtectedFileChanged,
        subject,
        "Protected",
    )];
    let mut app = opened(overview, results, &named);

    for at_the_end in [false, true] {
        if at_the_end {
            press(&mut app, KeyCode::Char('G'));
            press(&mut app, KeyCode::Char('k'));
            press(&mut app, KeyCode::Char('k'));
            answer(&mut app, &named);
        }
        let screen = text(&render(&mut app, 80, 24));
        let times = screen.matches("the_name_at_the_end.rs").count();
        assert!(times >= 2, "in the list and over the text:\n{screen}");
    }
    press(&mut app, KeyCode::Char('a'));
    let screen = text(&render(&mut app, 80, 24));
    assert!(screen.contains("the_name_at_the_end.rs"), "{screen}");
    assert!(screen.contains("Approve task 1?"), "{screen}");
}

#[test]
fn a_long_note_fills_its_row_in_the_list_and_does_not_leave_it() {
    let (overview, mut results) = with_a_note();
    results.details.signals[0].detail = format!("{NOTE_LEFT}{}", "x".repeat(200));
    let mut app = opened(overview, results, &named);
    for (width, height) in [(120, 34), (80, 24)] {
        let screen = text(&render(&mut app, width, height));
        assert!(screen.contains("xxx… │"), "{screen}");
    }
}

#[test]
fn why_a_task_stopped_is_what_to_look_at_unless_it_goes_on_by_itself() {
    let stopped = task(1, TaskState::Error, "remove the variable", 60);
    let goes_on = resumes_after(Duration::from_hours(3));
    for (overview, heading, other) in [
        (stopped, "look at  ━", "why it stopped"),
        (goes_on, "why it stopped", "look at"),
    ] {
        let results = results(&overview);
        let shown = screen(&mut opened(overview.clone(), results, &named));
        assert!(shown.contains(heading), "{shown}");
        assert!(!shown.contains(other), "{shown}");
        assert!(shown.contains(&overview.reason), "{shown}");
    }
}

#[test]
fn a_long_reason_of_a_decision_shows_its_end_in_the_list() {
    let overview = task(1, TaskState::Failed, "rejected by you", 60);
    let mut results = results(&overview);
    results.details.decision = Some(Decision {
        by: Decider::User,
        commit: "c0de".to_owned(),
        verdict: Verdict::Rejected {
            reason: format!("{}the end of the reason", "a word ".repeat(40)),
        },
    });
    let mut app = opened(overview, results, &named);
    press(&mut app, KeyCode::Char('j'));
    for (width, height) in [(120, 34), (80, 24)] {
        let screen = text(&render(&mut app, width, height));
        assert!(screen.contains("the end of the reason │"), "{screen}");
    }
}

#[test]
fn a_file_whose_patch_is_empty_says_that_git_shows_no_difference() {
    let overview = task(1, TaskState::Passed, "all checks passed", 60);
    let results = changed(results(&overview), &[], &[("a.rs", Some((0, 0)))]);
    let mut app = opened(overview, results, &named);
    let at = place(&screen(&mut app), "a.rs");
    click(&mut app, at);
    answer(&mut app, &|_| [String::new(), String::new()]);

    let shown = screen(&mut app);

    assert!(shown.contains("Git shows no difference."), "{shown}");
}

#[test]
fn a_long_name_of_an_agent_leaves_room_for_what_was_asked() {
    let overview = Task {
        prompt: Some("Make the login work again after the session has ended".to_owned()),
        ..task(1, TaskState::Running, "setup finished", 60)
    };
    let mut results = results(&overview);
    results.details.agent = Some("claude-with-the-long-name".to_owned());
    let mut app = opened(overview, results, &named);

    for (columns, rows) in [(120, 40), (80, 24)] {
        let shown = text(&render(&mut app, columns, rows));
        let mut parts = shown.split(['│', '\n']);
        let row = parts.find_map(|part| part.trim().strip_prefix("▸ "));
        let row = row.unwrap_or_else(|| panic!("nothing is chosen on:\n{shown}"));
        let (asked, agent) = row
            .split_once("…  ")
            .unwrap_or_else(|| panic!("what was asked is not cut in {row:?}:\n{shown}"));

        assert!(asked.starts_with("Make the login work"), "{shown}");
        assert!(agent.starts_with("claude-with-"), "{shown}");
        assert!(agent.ends_with('…'), "{shown}");
        let (used, room) = (crate::text::width(agent), crate::text::width(row));
        assert!(used <= room / 3, "{used} of {room} columns:\n{shown}");
    }
}

#[test]
fn slash_finds_in_the_text_and_n_and_shift_n_go_on_from_either_part() {
    let overview = task(1, TaskState::Running, "setup finished", 60);
    let mut running = results(&overview);
    running.details.logs = vec![log("agent", "agent", false)];
    let read = |_: &Source| {
        let lines = (0..200).map(|line| format!("line {line}.\n"));
        [lines.collect::<String>(), String::new()]
    };
    for pane in ['h', 'l'] {
        let mut app = opened(overview.clone(), running.clone(), &read);
        press(&mut app, KeyCode::Char(pane));
        let before = screen(&mut app);
        press(&mut app, KeyCode::Char('N'));
        assert_eq!(screen(&mut app), before, "nothing was looked for yet");

        let find = |app: &mut App, text: &str| {
            press(app, KeyCode::Char('/'));
            app.event(Event::Paste(text.to_owned()));
            press(app, KeyCode::Enter);
            screen(app)
        };
        // The end of the log is in view, so the search goes round.
        let mut shown = find(&mut app, "LINE 15");
        let modified = KeyEvent::new(KeyCode::Esc, KeyModifiers::ALT);
        app.event(Event::Key(modified));
        assert_eq!(screen(&mut app), shown, "only esc alone ends the search");
        for (key, line) in [
            ('n', 15),
            ('n', 150),
            ('n', 151),
            ('N', 152),
            ('N', 151),
            ('N', 150),
            ('N', 15),
            ('n', 159),
            ('n', 15),
        ] {
            assert!(shown.contains(&format!("▸line {line}.")), "{line}: {shown}");
            press(&mut app, KeyCode::Char(key));
            shown = screen(&mut app);
        }

        let nothing = find(&mut app, "not there");
        assert!(nothing.contains("This text does not have it."), "{nothing}");

        // The first esc ends the search, and the next one goes back.
        let pane = app.details.as_ref().unwrap().pane;
        press(&mut app, KeyCode::Esc);
        let details = app.details.as_ref().unwrap();
        assert!(details.search.is_none() && details.pane == pane);
        press(&mut app, KeyCode::Esc);
        assert!({ app.details.as_ref() }.is_none_or(|details| details.pane != pane));
    }
}

#[test]
fn ctrl_d_and_ctrl_u_move_the_text_by_half_of_its_height() {
    let overview = task(1, TaskState::Running, "setup finished", 60);
    let mut running = results(&overview);
    running.details.logs = vec![log("agent", "agent", false)];
    let read = |_: &Source| {
        let lines = (0..200).map(|line| format!("line {line}.\n"));
        [lines.collect::<String>(), String::new()]
    };
    let mut app = opened(overview, running, &read);
    press(&mut app, KeyCode::Char('l'));
    press(&mut app, KeyCode::Char('g'));
    press(&mut app, KeyCode::Char('g'));
    let has = |app: &mut App, line: &str| screen(app).contains(line);
    assert!(has(&mut app, "line 0."));
    app.event(Event::Key(control('d')));
    assert!(!has(&mut app, "line 0."));
    app.event(Event::Key(control('u')));
    assert!(has(&mut app, "line 0."));
}

#[test]
fn the_new_keys_do_nothing_in_the_details_before_anything_was_read() {
    let overview = task(1, TaskState::Running, "setup finished", 60);
    let mut app = app(Scheme::Plain, vec![overview]);
    screen(&mut app);
    press(&mut app, KeyCode::Enter);

    for key in ['g', 'G', 'N'] {
        press(&mut app, KeyCode::Char(key));
        assert!(screen(&mut app).contains("Reading the results"));
    }
    press(&mut app, KeyCode::Char('/'));
    app.event(Event::Paste("a".to_owned()));
    press(&mut app, KeyCode::Enter);
    assert!(screen(&mut app).contains("Reading the results"));
}

/// The details of the only task, which passed and has the pull request 40.
fn of_pull_request(overview: Task) -> App {
    let files = [("src/mailer.rs", Some((12, 5)))];
    let results = changed(results(&overview), &["Use the new logger"], &files);
    opened(overview, results, &named)
}

/// The row with the steps and the one with the state, without the frame.
fn header(app: &mut App) -> [String; 2] {
    let screen = screen(app);
    let top = usize::from(app.hits.window().0.y);
    let row = |at: usize| {
        let line = screen.lines().nth(top + at).unwrap();
        line.split('┃').nth(1).unwrap().trim().to_owned()
    };
    [row(1), row(2)]
}

#[test]
fn the_details_of_a_failed_task_say_what_became_of_its_retries() {
    let status = |overview: Task| {
        let mut app = of_pull_request(overview.clone());
        screen(&mut app);
        let details = app.details.as_ref().unwrap();
        let looked = &app.spaces.shown().looked;
        let keys = app.settings.keys();
        let status = super::Status::of(&overview, details, looked, here(), keys);
        (status.more, status.next)
    };
    let by_itself = "next: the agent, by itself";
    let failed = "test: exit code 1";
    let (more, next) = status(failed_with_retries(0, None));
    assert_eq!(more, format!("{failed} · retry in 40s"));
    assert_eq!(next, by_itself);
    let (more, next) = status(failed_with_retries(1, None));
    assert_eq!(more, format!("{failed} · retry in 1m · retries: 1 of 2"));
    assert_eq!(next, by_itself);
    let (more, next) = status(failed_with_retries(0, Some("test")));
    let why = "0 of 2, no more because \"test\" failed twice in a row";
    assert_eq!(more, format!("{failed} · retries: {why}"));
    assert_ne!(next, by_itself);
    let (more, _) = status(Task {
        state: TaskState::Error,
        ..failed_with_retries(2, None)
    });
    assert_eq!(more, format!("{failed} · retries: 2 of 2"));
    let (more, next) = status(Task {
        state: TaskState::Queued,
        ..failed_with_retries(2, None)
    });
    assert_eq!(more, failed);
    assert_eq!(next, "next: the agent");
}

#[test]
fn of_a_conversation_and_of_an_agent_that_waits_only_how_long_it_is_quiet_is_said() {
    for (interactive, waits_for_user, more) in [
        (true, false, "quiet 4m"),
        (false, true, "quiet 4m"),
        (false, false, "the agent works · quiet 4m"),
    ] {
        let mut overview = task(1, TaskState::Running, "ready", 600);
        overview.interactive = interactive;
        overview.activity = Some(Activity {
            last_output: Some(now() - Duration::from_mins(4)),
            last_operation: None,
            waits_for_user,
        });
        let mut app = of_pull_request(overview.clone());
        screen(&mut app);
        let details = app.details.as_ref().unwrap();
        let looked = &app.spaces.shown().looked;
        let keys = app.settings.keys();
        let status = super::Status::of(&overview, details, looked, here(), keys);
        assert_eq!(status.more, more, "{interactive} {waits_for_user}");
    }
}

#[test]
fn the_details_say_why_nook_began_a_run_or_its_checks_by_itself() {
    let overview = failed_with_retries(0, None);
    let mut results = changed(results(&overview), &[], &[]);
    results.details.began_again = vec!["resumed".to_owned(), "checked again".to_owned()];
    let mut app = opened(overview, results, &named);
    let [_, state] = header(&mut app);
    assert!(state.contains(" · resumed · checked again"), "{state}");
}

#[test]
fn the_state_line_says_that_a_task_is_stuck_and_that_new_commits_are_pushed() {
    let behind = stuck(3, (1, TaskState::Dropped));
    let [_, state] = header(&mut of_pull_request(behind));
    assert!(state.contains(" stuck  "), "{state}");

    let ahead = Task {
        commit: Some("1a7e".to_owned()),
        ..with_status(1, github(), 60)
    };
    let [steps, _] = header(&mut of_pull_request(ahead));
    assert!(
        steps.ends_with("next: a push to the pull request"),
        "{steps}"
    );
}

#[test]
fn no_pull_request_is_announced_for_a_task_that_changed_nothing() {
    let changed = task(1, TaskState::Passed, "all checks passed", 60);
    assert!(changed.commit.is_some());
    assert_eq!(super::next_of_ready(&changed), "next: a pull request");

    let nothing = Task {
        commit: None,
        ..changed
    };
    assert_eq!(super::next_of_ready(&nothing), "");
}

/// The user knows the rest already.
#[test]
fn a_task_that_passed_after_a_fix_opens_at_what_the_fix_changed() {
    let overview = task(1, TaskState::Passed, "all checks passed", 60);
    let files = [("src/mailer.rs", Some((12, 5)))];
    let messages = ["Use the new logger", "Correct the test", "Correct the docs"];
    let results = changed(results(&overview), &messages, &files);
    let mut results = checked(
        checked(results, "test", 1, OnFail::Fail),
        "test",
        0,
        OnFail::Fail,
    );
    let commits = results.commits.as_ref().unwrap();
    let [first, second] = [0, 1].map(|at| commits[at].hash.clone());
    results.details.checks[0].result.commit = first;
    results.details.checks[1].run = 2;
    let run = agent_run(1, "claude", "Change the mailer", "Change the mailer");
    let fix = fix_run(2, "claude", "Fix what is wrong", "Fix what is wrong");
    let mut results = asked_in(results, vec![run, fix]);
    results.details.settled_in_run = None;

    let app = opened(overview, results, &named);

    let chosen = &app.details.as_ref().unwrap().current().unwrap().id;
    assert_eq!(*chosen, ItemId::Commit(second));
}

#[test]
fn the_state_line_of_a_pull_request_that_needs_the_user_says_what_comes_next() {
    use PullRequestCheckOutcome::{CutOff, Failed, Running};
    use ReviewVerdict::ChangesRequested;
    let waits = "✓ agent ─ ✓ gates ─ - you ─ ? PR";
    let fix = "f gives the agent what is wrong, with the end of the logs";
    let merged_but_open = in_state(github(), PullRequestState::Merged);
    let ahead = |status| Task {
        commit: Some("1a7e".to_owned()),
        ..with_status(1, status, 60)
    };
    let cases = [
        (
            with_status(
                1,
                with_review(github(), "mika", ChangesRequested, false),
                60,
            ),
            "? undecided  PR #40 changes requested",
            "f gives the review to the agent",
        ),
        (
            with_status(1, with_check(github(), "test", Failed), 60),
            "? undecided  PR #40 CI failed: test",
            fix,
        ),
        (
            // It is of another app.
            with_status(1, with_check(github(), "test", CutOff), 60),
            "? undecided  PR #40 CI cut off, no result: test",
            fix,
        ),
        (
            with_status(1, cut_off_on_github(1), 60),
            "? undecided  PR #40 CI cut off, no result: Try mutants (9)",
            "c runs the checks on GitHub again",
        ),
        (
            with_status(1, cut_off_on_github(2), 60),
            "? undecided  PR #40 CI cut off 2 times, maybe by the code: Try mutants (9)",
            fix,
        ),
        (
            with_status(1, conflicting(github(), None), 60),
            "? undecided  PR #40 conflicts with main",
            "f lets the agent merge the base branch",
        ),
        (
            with_status(1, in_state(github(), PullRequestState::Closed), 60),
            "? undecided  PR #40 was closed without a merge",
            "f lets the agent do it another way",
        ),
        (
            with_status(1, merged_but_open.clone(), 60),
            "? undecided  PR #40 was merged, but the task is open",
            "`nook task clean 1` closes the task and removes its worktree",
        ),
        (
            ahead(merged_but_open),
            "? undecided  PR #40 was merged, but the task is open",
            "p opens a new pull request",
        ),
    ];
    for (overview, state, next) in cases {
        let mut app = of_pull_request(overview);

        let [steps, status] = header(&mut app);

        assert!(status.starts_with(state), "{status:?} is not {state:?}");
        assert!(
            steps.ends_with(next),
            "{steps:?} does not end with {next:?}"
        );
        let steps = steps.split("  ").next().unwrap();
        if state.starts_with('?') {
            assert_eq!(steps, waits);
        }
    }
    let mut app = of_pull_request(with_status(1, with_check(github(), "lint", Running), 60));
    let [steps, status] = header(&mut app);
    assert!(
        status.starts_with("✓ ready  PR #40 ▸ checks run"),
        "{status}"
    );
    assert!(
        steps.starts_with("✓ agent ─ ✓ gates ─ - you ─ ▸ PR "),
        "{steps}"
    );
    assert!(steps.ends_with("  it cannot be merged yet"), "{steps}");

    let mut app = of_pull_request(with_status(1, github(), 60));
    let [steps, status] = header(&mut app);
    assert!(
        status.starts_with("✓ ready  PR #40 ✓ ready to merge"),
        "{status}"
    );
    assert!(steps.ends_with("  m merges it"), "{steps}");

    let mut app = of_pull_request(with_status(1, other_commits(), 60));
    let [steps, status] = header(&mut app);
    let state = "✓ ready  PR #40 has other commits, ✓ checks passed";
    assert!(status.starts_with(state), "{status}");
    let next = "  O opens GitHub, to merge it there";
    assert!(steps.ends_with(next), "{steps}");
}

#[test]
fn the_state_line_offers_no_other_pull_request_while_a_merged_task_cannot_be_closed() {
    let merged_but_open = Task {
        commit: Some("1a7e".to_owned()),
        ..with_status(1, in_state(github(), PullRequestState::Merged), 60)
    };
    let clean = "`nook task clean 1` tries at once to close the task";
    for (not_closed, next) in [
        (&[][..], "p opens a new pull request"),
        // This passes by itself, and nobody has to do anything.
        (&[(1, None)], "next: Nook tries again to close it"),
        (&[(1, Some("a lock"))], clean),
    ] {
        let mut app = of_pull_request(merged_but_open.clone());
        tell_not_closed(&mut app, merged_but_open.state_event, not_closed);
        let live = &app.spaces.shown().live;
        let fresh = results(live.task(merged_but_open.id).unwrap());
        give_results(&mut app, fresh);
        let [steps, _] = header(&mut app);
        assert!(steps.ends_with(next), "{steps}");
    }
}

#[test]
fn the_text_of_a_pull_request_with_other_commits_says_what_to_do_and_what_github_says() {
    let mut app = of_pull_request(with_status(1, other_commits(), 60));
    let shown = screen(&mut app);
    for text in [
        "other commits     no gate checked them, so merge it on GitHub",
        "checks on GitHub  ✓ test",
        "review            approved by mika",
    ] {
        assert!(shown.contains(text), "{text:?} is not on\n{shown}");
    }

    let failed = with_check(other_commits(), "lint", PullRequestCheckOutcome::Failed);
    let mut app = of_pull_request(with_status(1, failed, 60));
    let shown = screen(&mut app);
    let row = |line: &&str| line.contains("other commits     no gate checked them");
    let row = shown.lines().find(row).expect(&shown);
    assert!(!row.contains("merge it"), "{row}");
}

#[test]
fn the_state_line_of_a_merged_task_says_merged() {
    let overview = Task {
        previous_state: Some(TaskState::Passed),
        pull_request: Some(crate::fixtures::pull_request(9)),
        ..task(9, TaskState::Merged, "PR #38", 2 * 86400)
    };
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    screen(&mut app);
    press(&mut app, KeyCode::Char('v'));
    press(&mut app, KeyCode::Enter);
    give_results(&mut app, results(&overview));

    let [steps, status] = header(&mut app);

    assert!(
        steps.starts_with("✓ agent ─ ✓ gates ─ - you ─ ✓ PR"),
        "{steps}"
    );
    assert!(status.starts_with("✓ merged  PR #38"), "{status}");
}

#[test]
fn the_pull_request_is_the_first_choice_and_says_its_problem_in_the_heading() {
    let look_at = "look at  ━━  1 of 1";
    for (status, heading, says) in [
        (mika_asks_for_changes(), look_at, "the review on PR #40"),
        (test_fails_on_github(), look_at, "CI failed"),
        (
            conflicting(github(), None),
            look_at,
            "the pull request conflicts",
        ),
        (
            in_state(github(), PullRequestState::Closed),
            look_at,
            "the pull request was closed",
        ),
        (
            in_state(github(), PullRequestState::Merged),
            look_at,
            "the pull request was merged",
        ),
        (github(), "pull request", "#40 Task number 1"),
    ] {
        let mut app = of_pull_request(with_status(1, status, 60));

        let screen = screen(&mut app);

        let rows: Vec<&str> = screen.lines().collect();
        let is_chosen = |row: &&str| row.contains(&format!("▸ {says}"));
        let chosen = rows.iter().position(is_chosen).expect(&screen);
        // The window has a frame, and the list in it has one too.
        let in_the_window = rows[chosen - 1].split('┃').nth(1).expect(&screen);
        let above = in_the_window.split('│').nth(1).expect(&screen);
        assert_eq!(above.trim(), heading, "{screen}");
        assert!(screen.contains("╭─ pull request #40 ─"), "{screen}");
    }
}

#[test]
fn why_a_task_was_not_pushed_is_the_first_choice() {
    for (overview, below, title) in [
        (
            task(1, TaskState::Passed, "recorded", 60),
            "the remote said no",
            "Nook could not push",
        ),
        (
            with_status(1, github(), 60),
            "pull request #40",
            "pull request #40",
        ),
    ] {
        let overview = Task {
            commit: Some("1a7e".to_owned()),
            push_failed: Some(PushFailed {
                commit: "1a7e".to_owned(),
                detail: "the remote said no".to_owned(),
                in_update: false,
            }),
            ..overview
        };
        let mut app = of_pull_request(overview);

        let [steps, _] = header(&mut app);
        let screen = screen(&mut app);

        assert!(steps.ends_with("p tries the push again"), "{steps}");
        assert!(screen.contains("▸ Nook could not push"), "{screen}");
        assert!(screen.contains(&format!("│   {below} ")), "{screen}");
        assert!(screen.contains(&format!("╭─ {title}")), "{screen}");
        assert!(screen.contains("the remote said "), "{screen}");
        // It is not said a second time below that.
        for heading in ["│ not pushed", "│ no pull request"] {
            assert!(!screen.contains(heading), "{screen}");
        }
    }
}

#[test]
fn an_issue_that_changed_is_shown() {
    for lost_label in [true, false] {
        let overview = Task {
            issue: Some(crate::fixtures::issue(47)),
            issue_change: IssueChange {
                lost_label,
                ..IssueChange::default()
            },
            ..task(1, TaskState::Passed, "recorded", 60)
        };
        let mut app = of_pull_request(overview);
        let shown = screen(&mut app);
        for text in ["the issue changed", "it lost the label"] {
            assert_eq!(shown.contains(text), lost_label, "{text:?}\n{shown}");
        }

        // It comes after what was asked, and its text is beside the list.
        press(&mut app, KeyCode::Char('g'));
        press(&mut app, KeyCode::Char('j'));
        let chosen = screen(&mut app);
        let is_beside = chosen.contains("╭─ the issue changed ─");
        assert_eq!(is_beside, lost_label, "{chosen}");
    }
}

#[test]
fn an_issue_that_could_not_be_written_to_is_shown() {
    for has_failed in [true, false] {
        let overview = Task {
            issue: Some(crate::fixtures::issue(47)),
            ..task(1, TaskState::Passed, "recorded", 60)
        };
        let mut results = results(&overview);
        results.details.issue_write_failed = has_failed.then(|| "it is locked".to_owned());
        let mut app = opened(overview, results, &named);

        press(&mut app, KeyCode::Char('g'));
        press(&mut app, KeyCode::Char('j'));
        let shown = screen(&mut app);

        for text in ["▸ it is locked", "╭─ the issue does not have this state ─"] {
            assert_eq!(shown.contains(text), has_failed, "{text:?}\n{shown}");
        }
    }
}

#[test]
fn a_check_that_was_cut_off_is_told_from_a_failed_one() {
    let status = with_check(github(), "macos", PullRequestCheckOutcome::CutOff);
    let mut app = of_pull_request(with_status(1, status, 60));
    let shown = screen(&mut app);

    for text in [
        "check cut off, nook/1 into main",
        "checks on GitHub  ○ macos cut off, no result",
    ] {
        assert!(shown.contains(text), "{text:?} is not on\n{shown}");
    }
}

#[test]
fn a_failed_check_and_the_one_that_runs_for_it_are_one_on_the_screen() {
    use PullRequestCheckOutcome::{Running, RunningAgain};
    let status = with_check(github(), "test (job 7)", Running);
    let status = with_check(status, "test (job 2)", RunningAgain);
    let mut status = with_log(status, "test (job 2)");
    for check in &mut status.checks {
        check.alike = Some("test".to_owned());
    }
    status.checks[1].kept = true;
    status.checks[1].job = Some(2);
    let mut app = of_pull_request(with_status(1, status, 60));
    let shown = screen(&mut app);

    for text in [
        "checks on GitHub  ▸ test runs again",
        "log of test  /logs/pull-request/test (job 2).log",
        "test: Nook knows nothing more about how it ended",
    ] {
        assert!(shown.contains(text), "{text:?} is not on\n{shown}");
    }
    assert!(!shown.contains("job 7"), "{shown}");
}

#[test]
fn the_text_of_a_pull_request_has_the_state_the_checks_the_review_and_every_comment() {
    use PullRequestCheckOutcome::{Failed, Passed, Running, RunningAgain};
    use ReviewVerdict::{Approved, ChangesRequested};
    let status = with_check(github(), "build", Passed);
    let status = with_check(with_check(status, "test", Failed), "lint", Running);
    let status = with_check(status, "docs", RunningAgain);
    let mut overview = with_status(1, with_log(status, "test"), 60);
    overview.issue = Some(crate::fixtures::issue(47));
    let mut app = of_pull_request(overview);
    let shown = screen(&mut app);

    for text in [
        "Task number 1",
        "check failed, nook/1 into main, 1 commit",
        "closes issue #47",
        "checks on GitHub  ✓ build  ✗ test  ▸ lint  ▸ docs runs again",
        "log of test  /logs/pull-request/test.log",
        "review            none yet",
    ] {
        assert!(shown.contains(text), "{text:?} is not on\n{shown}");
    }

    let status = with_review(github(), "mika", ChangesRequested, true);
    let status = with_review(status, "lee", Approved, false);
    let status = with_comment(status, "lee", None, "Looks right.\n\nShip it.");
    let status = with_comment(status, "mika", Some(("src/a.rs", 3)), "A line.");
    let status = with_comment(status, "mika", Some(("src/b.rs", 4)), "Another.");
    let mut status = conflicting(status, Some(&["src/a.rs"]));
    status.has_more = true;
    let mut app = of_pull_request(with_status(1, status, 60));
    let shown = text(&render(&mut app, 200, 40));

    for text in [
        "conflict, nook/1 into main",
        "checks on GitHub  none",
        "review            changes requested by mika, before the last push; approved by lee",
        "conflicts with main in",
        "  src/a.rs",
        "lee\n",
        "  Looks right.",
        "  Ship it.",
        "mika  src/a.rs:3",
        "  A line.",
        "mika  src/b.rs:4",
        "GitHub has more checks, reviews, or comments than are shown here.",
    ] {
        assert!(
            shown
                .lines()
                .any(|line| line.contains(text.trim_end_matches('\n'))),
            "{text:?} is not on\n{shown}"
        );
    }
    let unknown = conflicting(github(), None);
    let mut app = of_pull_request(with_status(1, unknown, 60));
    let shown = screen(&mut app);
    assert!(
        shown.contains("conflicts with main, but Nook could not find the files"),
        "{shown}"
    );
}

#[test]
fn a_pull_request_that_github_was_not_asked_about_says_so() {
    let overview = Task {
        pull_request: Some(crate::fixtures::pull_request(1)),
        ..task(1, TaskState::Passed, "every check passed", 60)
    };
    let mut app = of_pull_request(overview);

    let shown = screen(&mut app);

    assert!(shown.contains("GitHub was not asked yet"), "{shown}");
    assert!(shown.contains("✓ ready  PR #40"), "{shown}");
}

#[test]
fn when_github_does_not_answer_the_details_say_since_when() {
    let overview = with_status(1, mika_asks_for_changes(), 60);
    let mut app = of_pull_request(overview);
    lose_github(&mut app, 1, 12 * 60 + 5);
    let fresh = results(
        app.spaces
            .shown()
            .live
            .task(TaskId::new(1).unwrap())
            .unwrap(),
    );
    give_results(&mut app, fresh);

    let shown = screen(&mut app);

    // It is broken between words after what the reason itself says.
    let lines = shown.lines().filter_map(|line| line.split('│').nth(3));
    let said = lines.map(str::trim).collect::<Vec<_>>().join(" ");
    assert!(
        said.contains("GitHub does not answer since 12m: gh: could not resolve host"),
        "{said}\n{shown}"
    );
    assert!(
        shown.contains("PR #40 changes requested, as of 12m ago"),
        "{shown}"
    );
}

#[test]
fn text_from_github_cannot_change_the_screen() {
    let evil = "evil\u{1b}[2J\u{1b}]0;title\u{7}\u{202e}reversed\u{2066}\r\n\u{0}\u{7f}\u{9b}31m";
    let status = with_check(github(), evil, PullRequestCheckOutcome::Failed);
    let status = with_log(status, evil);
    let status = with_review(status, evil, ReviewVerdict::ChangesRequested, false);
    let status = with_comment(status, evil, Some((evil, 1)), evil);
    let mut status = conflicting(status, Some(&[evil]));
    status.base = evil.into();
    let mut overview = with_status(1, status, 60);
    overview.pull_request.as_mut().unwrap().title = evil.to_owned();
    overview.issue = Some(crate::fixtures::issue(47));
    for size in [(132, 40), (80, 24), (60, 20)] {
        let mut app = of_pull_request(overview.clone());
        lose_github(&mut app, 1, 90);
        let results = results(
            app.spaces
                .shown()
                .live
                .task(TaskId::new(1).unwrap())
                .unwrap(),
        );
        give_results(&mut app, results);
        for key in [None, Some('l'), Some('o')] {
            if let Some(key) = key {
                press(&mut app, KeyCode::Char(key));
            }
            let buffer = render(&mut app, size.0, size.1);
            for cell in &buffer.content {
                let symbol = cell.symbol();
                assert!(!symbol.chars().any(controls), "{symbol:?}");
            }
        }
    }
    let shown = {
        let mut app = of_pull_request(overview);
        screen(&mut app)
    };
    // The text is there, escaped.
    assert!(shown.contains("evil\\u{1b}[2J"), "{shown}");
    assert!(shown.contains("\\u{202e}reversed"), "{shown}");
}

#[test]
fn a_new_status_reaches_the_open_details_and_the_choice_and_the_place_stay() {
    let comments = (1..=30).fold(
        with_check(github(), "test", PullRequestCheckOutcome::Passed),
        |status, line| with_comment(status, "mika", None, &format!("Remark {line:02}.")),
    );
    let asks = with_review(
        comments.clone(),
        "mika",
        ReviewVerdict::ChangesRequested,
        false,
    );
    let overview = with_status(1, asks, 60);
    let mut app = of_pull_request(overview);
    // Every key is drawn, as it is in the program.
    let press_drawn = |app: &mut App, key| {
        press(app, KeyCode::Char(key));
        render(app, 100, 30);
    };
    render(&mut app, 100, 30);
    // Something else is chosen and then the pull request again, and then the text
    // is read down.
    press_drawn(&mut app, 'j');
    press_drawn(&mut app, 'k');
    press_drawn(&mut app, 'l');
    for _ in 0..40 {
        press_drawn(&mut app, 'j');
    }
    let before = text(&render(&mut app, 100, 30));
    assert!(before.contains("Remark 12."), "{before}");
    assert!(!before.contains("Remark 01."), "{before}");
    let revision = app.wanted().unwrap().revision;

    // The pull request is approved. The state of the task does not change.
    let approved = with_review(comments, "lee", ReviewVerdict::Approved, false);
    observe(&mut app, 1, approved);

    assert_ne!(app.wanted().unwrap().revision, revision, "it is read again");
    let overview = app
        .spaces
        .shown()
        .live
        .task(TaskId::new(1).unwrap())
        .unwrap();
    assert_eq!(overview.state, TaskState::Passed);
    let fresh = results(overview);
    give_results(&mut app, fresh);

    let after = text(&render(&mut app, 100, 30));
    assert!(
        after.contains("✓ ready  PR #40 ✓ ready to merge"),
        "{after}"
    );
    assert!(after.contains("Remark 12."), "{after}");
    assert!(!after.contains("Remark 01."), "{after}");
    assert!(
        after.contains("▸ #40 Task number 1"),
        "the choice stays\n{after}"
    );
    // The rows below the review are the same, and the text pane has the keys.
    let in_view = |screen: &str| {
        let remarks = screen.split("Remark ").skip(1);
        remarks.map(|it| it[..2].to_owned()).collect::<Vec<_>>()
    };
    // Nothing is said above the text anymore, so there is room for more of it.
    let (before, after) = (in_view(&before), in_view(&after));
    assert_eq!(before, after[..before.len()]);
    // The new state is in the text, above the place.
    press_drawn(&mut app, 'g');
    let top = text(&render(&mut app, 100, 30));
    assert!(top.contains("approved by lee"), "{top}");
}

#[test]
fn a_closed_pull_request_offers_another_one_and_an_open_one_a_push() {
    let ahead = |status| Task {
        commit: Some("1a7e".to_owned()),
        ..with_status(1, status, 60)
    };
    let closed = in_state(github(), PullRequestState::Closed);
    for (overview, button) in [
        (with_status(1, closed, 60), "p Open a pull request"),
        (ahead(github()), "p Push to the pull request"),
    ] {
        let mut app = of_pull_request(overview);

        let shown = screen(&mut app);

        assert!(shown.contains(button), "{button:?} is not on\n{shown}");
    }
}

#[test]
fn a_task_behind_a_dropped_one_says_how_to_free_it_and_another_one_what_comes_next() {
    let behind = stuck(2, (1, TaskState::Dropped));
    let waits = Task {
        turn: None,
        ..stuck(2, (1, TaskState::Running))
    };
    let free = "C does not let it wait for what was given up";
    let next = "next: the agent, once they are done";
    let correct = ", and this one starts by itself";
    let issue = IssueRef {
        repository: None,
        number: 4,
    };
    let status = BlockerStatus::NotPlanned;
    let not_planned = Task {
        blocked_by: vec![Blocker { issue, status }],
        ..waits.clone()
    };
    let unblock = "from what blocks the issue on GitHub";
    for (overview, says, not) in [
        (behind, free, next),
        (not_planned, unblock, next),
        (conflicted(4), correct, next),
        (waits, next, free),
    ] {
        let results = results(&overview);
        let shown = screen(&mut opened(overview, results, &named));
        assert!(shown.contains(says), "no {says:?} on:\n{shown}");
        assert!(!shown.contains(not), "{not:?} is on:\n{shown}");
    }
}

#[test]
fn the_buttons_for_a_pull_request_that_needs_the_user_are_large() {
    let waits = with_status(1, mika_asks_for_changes(), 60);
    let fine = with_status(1, github(), 60);
    for (overview, large) in [(waits, true), (fine, false)] {
        let mut tall = of_pull_request(overview.clone());
        let shown = screen(&mut tall);
        assert_eq!(shown.contains("O Open on GitHub"), large, "{shown}");
        assert!(shown.contains("i Talk to the agent"), "{shown}");
        assert!(shown.contains("O GitHub") != large, "{shown}");

        // With too few rows, they are small.
        let mut short = of_pull_request(overview);
        let shown = text(&render(&mut short, 132, 22));
        assert!(!shown.contains("O Open on GitHub"), "{shown}");
        assert!(shown.contains("O GitHub"), "{shown}");
    }
}
