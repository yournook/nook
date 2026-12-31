use std::time::Duration;

use nook_protocol::activity::Activity;
use nook_protocol::config::OnFail;
use nook_protocol::dependency::{Blocker, BlockerStatus};
use nook_protocol::event::{
    AgentNote, Decider, Decision, IssueChange, PushFailed, SignalKind, Verdict,
};
use nook_protocol::issue::Issue;
use nook_protocol::issue::known::IssueRef;
use nook_protocol::note::{LastMessage, NOTE_LEFT};
use nook_protocol::status::{AgentReport, StepLog};
use nook_protocol::task::{Task, TaskState};

use super::{ItemId, Show};
use crate::app::App;
use crate::fixtures::*;
use crate::parts::control;
use crate::reader::{Piece, Read, Results, Source};
use crate::select::Place;
use crate::text::sentence;
use crate::theme::Scheme;

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseEventKind};

pub(super) const SIZE: (u16, u16) = (132, 40);

pub(super) fn screen(app: &mut App) -> String {
    text(&render(app, SIZE.0, SIZE.1))
}

/// Opens the only task.
pub(super) fn opened(
    overview: Task,
    results: Results,
    read: &dyn Fn(&Source) -> [String; 2],
) -> App {
    let mut app = app(Scheme::Plain, vec![overview]);
    screen(&mut app);
    open(&mut app, results, read);
    app
}

/// Presses a key, and reads what is chosen then.
pub(super) fn press_and_read(app: &mut App, code: KeyCode) -> String {
    press(app, code);
    answer(app, &named);
    screen(app)
}

/// The column and the row of `what` on the screen.
pub(super) fn place(screen: &str, what: &str) -> (u16, u16) {
    let found = screen.lines().zip(0..).find_map(|(line, row)| {
        let (before, _) = line.split_once(what)?;
        Some((u16::try_from(crate::text::width(before)).unwrap(), row))
    });
    found.unwrap_or_else(|| panic!("no {what:?} on:\n{screen}"))
}

/// A run of the agent that said `message` and left `note`, if there are any.
pub(super) fn said(run: u32, message: Option<&str>, left: Option<AgentNote>) -> AgentReport {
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
fn tests_that_moved_are_one_reason_that_shows_each_of_them() {
    let (overview, mut results) = several_signals();
    results.details.signals = vec![moved_tests()];
    let mut app = opened(overview, results, &named);

    let shown = screen(&mut app);
    for says in [
        "▸ Test weakened",
        "╭─ Moved tests ─",
        "adds from src/store.rs:12 to src/add.rs:8",
        "reads from src/store.rs:20 to src/read.rs:8",
    ] {
        assert!(shown.contains(says), "no {says:?} on:\n{shown}");
    }
    // The row of the kind does not repeat the line below it.
    let row = shown.lines().find(|line| line.contains("▸ Test weakened"));
    assert!(!row.unwrap().contains("2 tests"), "{shown}");
    let below = shown
        .lines()
        .any(|line| line.contains("   2 tests moved to"));
    assert!(below, "{shown}");

    press(&mut app, KeyCode::Char('a'));
    let shown = screen(&mut app);
    assert!(shown.contains("Test weakened  2 tests moved to"), "{shown}");
}

#[test]
fn branches_that_changed_are_one_reason_that_shows_each_of_them() {
    let (overview, mut results) = several_signals();
    results.details.signals = vec![changed_refs()];
    let mut app = opened(overview, results, &named);

    let shown = screen(&mut app);
    for says in [
        "▸ Ref changed",
        "╭─ Changed branches and tags ─",
        "refs/heads/a was created at c0ffee",
        "refs/heads/b was deleted at ba5e",
    ] {
        assert!(shown.contains(says), "no {says:?} on:\n{shown}");
    }
    // The row of the kind does not repeat the line below it.
    let row = shown.lines().find(|line| line.contains("▸ Ref changed"));
    assert!(!row.unwrap().contains("2 branches"), "{shown}");
    let below = { shown.lines() }.any(|line| line.contains("   2 branches or tags"));
    assert!(below, "{shown}");

    press(&mut app, KeyCode::Char('a'));
    let shown = screen(&mut app);
    assert!(shown.contains("Ref changed  2 branches or tags"), "{shown}");
}

#[test]
fn a_focused_test_is_on_the_card_and_in_the_details() {
    let (overview, results) = with_a_focused_test();
    let mut app = app(Scheme::Plain, vec![overview]);
    screen(&mut app);
    give_results(&mut app, results.clone());
    let shown = screen(&mut app);
    let says = "Only focused tests run";
    assert!(shown.contains(says), "no {says:?} on:\n{shown}");

    open(&mut app, results, &named);
    let shown = screen(&mut app);
    for says in ["▸ Test focused", "only focused tests run, because \"Cart::"] {
        assert!(shown.contains(says), "no {says:?} on:\n{shown}");
    }
}

#[test]
fn what_an_agent_says_cannot_change_the_screen() {
    let evil = "evil\u{1b}[2J\u{1b}]0;title\u{7}\u{202e}reversed\u{2066}\r\n\u{0}\u{9b}31m";
    let (mut overview, mut results) = with_a_note();
    overview.note = Some(evil.to_owned());
    overview.reason = format!("{NOTE_LEFT}{evil}");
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
        open_more(&mut app);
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
    let overview = task(1, TaskState::Passed, "All checks passed", 60);
    let messages = ["Write a", "Change b", "Drop c"];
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
        nook_protocol::config::OnFail::Fail,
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
    let overview = task(1, TaskState::Passed, "All checks passed", 60);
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
    assert!(screen.contains("Changes  none"), "{screen}");
    assert!(screen.contains("Commits  none"), "{screen}");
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
    open_more(&mut app);

    assert!(screen(&mut app).contains("Agent  run 2"));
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
        place(&shown, "Look at"),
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
fn why_a_task_stopped_is_what_to_look_at_unless_it_goes_on_by_itself() {
    let stopped = task(1, TaskState::Error, "remove the variable", 60);
    let goes_on = resumes_after(Duration::from_hours(3));
    for (overview, heading, other) in [
        (stopped, "Look at  ━", "Why it stopped"),
        (goes_on, "Why it stopped", "Look at"),
    ] {
        let results = results(&overview);
        let shown = screen(&mut opened(overview.clone(), results, &named));
        assert!(shown.contains(heading), "{shown}");
        assert!(!shown.contains(other), "{shown}");
        assert!(shown.contains(&sentence(&overview.reason)), "{shown}");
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
    open_more(&mut app);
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
pub(super) fn of_pull_request(overview: Task) -> App {
    let files = [("src/mailer.rs", Some((12, 5)))];
    let results = changed(results(&overview), &["Use the new logger"], &files);
    opened(overview, results, &named)
}

/// The row with the steps and the one with the state, without the frame.
pub(super) fn header(app: &mut App) -> [String; 2] {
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
    let by_itself = "Next: the agent, by itself";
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
    assert_eq!(next, "Next: the agent");
}

#[test]
fn of_a_conversation_and_of_an_agent_that_waits_only_how_long_it_is_quiet_is_said() {
    for (interactive, waits_for_user, more) in [
        (true, false, "Quiet 4m"),
        (false, true, "Quiet 4m"),
        (false, false, "The agent works · quiet 4m"),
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
fn why_a_task_was_not_pushed_is_the_first_choice() {
    for (overview, below, title) in [
        (
            task(1, TaskState::Passed, "recorded", 60),
            "The remote said no",
            "Nook could not push",
        ),
        (
            with_status(1, github(), 60),
            "Pull request #40",
            "Pull request #40",
        ),
    ] {
        let overview = Task {
            commit: Some("1a7e".to_owned()),
            push_failed: Some(PushFailed {
                commit: "1a7e".to_owned(),
                detail: "the remote said no".to_owned(),
                in_update: false,
                tries_again: false,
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
        for heading in ["│ not pushed", "│ No pull request"] {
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
        for text in ["The issue changed", "It lost the label"] {
            assert_eq!(shown.contains(text), lost_label, "{text:?}\n{shown}");
        }

        // It comes after what was asked, and its text is beside the list.
        press(&mut app, KeyCode::Char('g'));
        press(&mut app, KeyCode::Char('j'));
        let chosen = screen(&mut app);
        let is_beside = chosen.contains("╭─ The issue changed ─");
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

        for text in ["▸ It is locked", "╭─ The issue does not have this state ─"] {
            assert_eq!(shown.contains(text), has_failed, "{text:?}\n{shown}");
        }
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
    let next = "Next: the agent, once they are done";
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

/// The titles of the lists of the details, as they are shown.
fn titles(app: &App) -> Vec<String> {
    let shown = app.details.as_ref().unwrap().shown();
    shown.map(|section| section.title.clone()).collect()
}

/// A task that ran twice, needs a decision, and has a message of each run.
fn with_much_beside_it() -> App {
    let (overview, results) = several_signals();
    let runs = [1, 2].map(|run| said(run, Some("Done."), None));
    let mut results = asked_in(results, runs.to_vec());
    results.details.stops = 1;
    opened(overview, results, &named)
}

#[test]
fn what_is_seldom_needed_is_behind_one_item_that_enter_and_a_click_open() {
    let mut by_key = with_much_beside_it();
    let folded = titles(&by_key);
    assert_eq!(folded.last().unwrap(), "More");
    let shown = screen(&mut by_key);
    assert!(shown.contains("What the agent said, "), "{shown}");
    let mut by_mouse = by_key.clone();

    press_keys(&mut by_key, "G");
    let shown = screen(&mut by_key);
    let says = "enter in the list shows all of this there.";
    assert!(shown.contains(says), "{shown}");
    press(&mut by_key, KeyCode::Enter);
    let at = place(&screen(&mut by_mouse), "What the agent said, ");
    click(&mut by_mouse, at);
    for app in [&by_key, &by_mouse] {
        let opened = titles(app);
        let kept = folded.len() - 1;
        assert_eq!(opened[..kept], folded[..kept], "nothing else moves");
        assert_eq!(opened[kept], "What the agent said");
        assert!(opened.contains(&"History  stopped 1 time".to_owned()));
        assert!(!opened.contains(&"more".to_owned()));
        // The first of it is chosen.
        let chosen = app.details.as_ref().unwrap().current().unwrap();
        assert_eq!(chosen.title, "Last message  run 2");
    }
}

/// The last thing that a person has to know may never be behind an item.
#[test]
fn what_decides_about_a_task_is_never_behind_more() {
    let (overview, _) = several_signals();
    let overview = with_new_commits(Task {
        push_failed: Some(PushFailed {
            commit: "c0de".to_owned(),
            detail: "no room".to_owned(),
            in_update: false,
            tries_again: false,
        }),
        ..overview
    });
    let results = asked_in(
        checked(results(&overview), "lint", 1, OnFail::Review),
        vec![said(1, Some("Done."), None)],
    );
    let mut app = opened(overview, results, &named);
    let shown = screen(&mut app);
    assert_eq!(titles(&app).last().unwrap(), "More", "{shown}");
    for says in ["Look at  ", "by you", "No pull request", "✗ lint"] {
        assert!(shown.contains(says), "{says:?} is not in\n{shown}");
    }
}

/// Neither one with the base branch, nor one that GitHub reports of the pull request.
#[test]
fn a_conflict_is_never_behind_more() {
    let status = conflicting(github(), Some(&["src/lib.rs"]));
    for overview in [
        conflicting_with_base(TaskState::NeedsReview),
        with_status(40, status, 60),
    ] {
        let mut results = asked_in(results(&overview), vec![said(1, Some("Done."), None)]);
        let details = &mut results.details;
        details.pull_request.clone_from(&overview.pull_request);
        details
            .pull_request_status
            .clone_from(&overview.pull_request_status);
        let mut app = opened(overview, results, &named);

        let shown = screen(&mut app);

        assert_eq!(titles(&app).last().unwrap(), "More", "{shown}");
        let has = |part: &str| shown.contains(part);
        assert!(has("onflict") && has("src/lib.rs"), "{shown}");
    }
}

/// The log of a step that runs is there at once, and stays for who reads it once it has ended.
#[test]
fn a_log_that_somebody_reads_does_not_go_behind_more_when_it_ends() {
    let overview = task(1, TaskState::Running, "setup finished", 60);
    let mut results = asked_in(results(&overview), vec![said(1, Some("Done."), None)]);
    results.details.stops = 1;
    results.details.logs[1].ended = false;
    let ended = {
        let mut results = results.clone();
        results.details.logs[1].ended = true;
        results
    };
    let mut app = opened(overview, results, &named);
    let chosen = |app: &App| {
        app.details
            .as_ref()
            .unwrap()
            .current()
            .unwrap()
            .title
            .clone()
    };
    let log = chosen(&app);
    assert_eq!(log, "Log of agent");

    let mut unread = app.clone();
    give_results(&mut unread, ended.clone());
    assert_eq!(titles(&unread).last().unwrap(), "More");

    press_keys(&mut app, "kj");
    give_results(&mut app, ended);
    assert_eq!(chosen(&app), log);
}
