use nook_protocol::event::{AgentNote, SignalKind, Subject};
use nook_protocol::note::NOTE_LEFT;
use nook_protocol::task::{Task, TaskState};

use crate::details::tests::{SIZE, opened, place, said, screen};
use crate::fixtures::*;

use ratatui::crossterm::event::KeyCode;

#[test]
fn the_note_is_the_first_choice_and_shows_all_of_it() {
    let (overview, results) = with_a_note();
    let mut app = opened(overview, results, &named);

    let shown = screen(&mut app);
    assert!(shown.contains("▸ Note left"), "{shown}");
    assert!(shown.contains("╭─ Note of the agent ─"), "{shown}");
    assert!(shown.contains("It needs an issue of its own."), "{shown}");
    assert!(shown.contains("and it can be wrong."), "{shown}");
    assert!(shown.contains("1 reason, all looked at"), "{shown}");
    // It is there once, as a reason to look.
    assert!(!shown.contains("The agent left a note "), "{shown}");
}

#[test]
fn a_long_note_keeps_its_beginning_and_a_long_path_its_end() {
    let about = |subject, detail: &str| {
        let signal = nook_protocol::event::Signal {
            kind: SignalKind::NoteLeft,
            subject: Some(subject),
            detail: detail.to_owned(),
        };
        crate::details::fit_about(&signal, 8).expect("a subject")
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

#[test]
fn approving_a_note_says_that_it_was_read() {
    let (overview, results) = with_a_note();
    let mut app = opened(overview, results.clone(), &named);
    press(&mut app, KeyCode::Char('a'));
    let read = "This says that you have read the note of the agent.";
    let shown = screen(&mut app);
    assert!(shown.contains(read), "{shown}");
    assert!(
        shown.contains("Note left  A retry can hang in the mailer"),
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
    open_more(&mut app);
    let shown = screen(&mut app);
    let (_, last) = place(&shown, "Last message  run 3");
    let first = place(&shown, "Last message  run 1");
    assert!(last < first.1, "{shown}");
    assert!(!shown.contains("Last message  run 2"), "{shown}");
    assert!(!shown.contains("The agent left a note"), "{shown}");

    click(&mut app, first);
    let shown = screen(&mut app);
    assert!(shown.contains("It said one."), "{shown}");
    assert!(!shown.contains("printed more"), "{shown}");

    // The only run needs no number, and a message can be the end of more.
    let mut only = said(1, Some("The end."), None);
    only.last_message.as_mut().unwrap().is_cut = true;
    let results = asked_in(crate::fixtures::results(&overview), vec![only]);
    let mut app = opened(overview, results, &named);
    open_more(&mut app);
    let shown = screen(&mut app);
    assert!(!shown.contains("Last message  run"), "{shown}");
    click(&mut app, place(&shown, "Last message"));
    let shown = screen(&mut app);
    assert!(shown.contains("The agent printed more before"), "{shown}");
}

#[test]
fn the_issue_from_a_note_that_is_a_signal_is_beside_it() {
    let (overview, mut results) = with_a_note();
    results.details.agent_runs[0].issue = Some(nook_protocol::event::NoteIssue {
        number: 61,
        url: "https://github.com/yournook/app/issues/61".to_owned(),
    });
    let mut app = opened(overview, results, &named);
    let shown = screen(&mut app);
    let row = shown.lines().find(|row| row.contains("Note left")).unwrap();
    assert!(row.contains("Issue #61"), "{shown}");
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
    assert!(shown.contains("✗ Failed  Note · test"), "{shown}");
    let (_, heading) = place(&shown, "The agent left a note");
    let last = place(&shown, "look here");
    let (_, first) = place(&shown, "the old one");
    assert!(heading < last.1 && last.1 < first, "{shown}");
    for (text, run) in [("look here", "Run 2"), ("the old one", "Run 1")] {
        let row = shown.lines().find(|row| row.contains(text)).unwrap();
        assert!(row.contains(run), "{row}");
    }
    click(&mut app, last);
    let shown = screen(&mut app);
    assert!(shown.contains("Note of the agent  run 2"), "{shown}");
    for text in ["and there", "its beginning or end", "cut here"] {
        assert!(shown.contains(text), "{text:?} is not on\n{shown}");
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
fn a_long_note_fills_its_row_in_the_list_and_does_not_leave_it() {
    let (overview, mut results) = with_a_note();
    results.details.signals[0].detail = format!("{NOTE_LEFT}{}", "x".repeat(200));
    let mut app = opened(overview, results, &named);
    for (width, height) in [(120, 34), (80, 24)] {
        let screen = text(&render(&mut app, width, height));
        assert!(screen.contains("xxx… │"), "{screen}");
    }
}
