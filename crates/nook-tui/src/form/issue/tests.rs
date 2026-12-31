use nook_protocol::event::{IssueOpened, NoteIssue};
use nook_protocol::note_issue::IssueDraft;
use nook_protocol::protocol::{Request, Response};
use nook_protocol::task::TaskState;

use crate::app::{App, Bottom};
use crate::asker::Ask;
use crate::fixtures::answers::{self, Asked};
use crate::fixtures::*;
use crate::form::tests::{SIZES, board, nothing_sent, nothing_sent_yet, only_request, refuse};
use crate::reader::Results;
use crate::theme::Scheme;
use crate::ui::Does;

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

/// The task with a note, with its details open at `size`.
fn noting(size: (u16, u16)) -> (App, Results) {
    let (overview, results) = with_a_note();
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, size.0, size.1);
    open(&mut app, results.clone(), &named);
    (app, results)
}

fn issue_61() -> NoteIssue {
    NoteIssue {
        number: 61,
        url: "https://github.com/yournook/app/issues/61".to_owned(),
    }
}

/// What the user wrote into the dialog for an issue: more in the title and the text.
fn write_more(app: &mut App) {
    type_keys(app, " now");
    press(app, KeyCode::Tab);
    type_keys(app, "Mine.");
}

#[test]
fn an_issue_goes_out_as_the_dialog_shows_it_with_the_title_of_the_user() {
    for size in SIZES {
        let (mut app, results) = noting(size);
        type_keys(&mut app, "I");
        assert!(screen(&mut app, size).contains("Drafting the issue from the note…"));
        let asked = answers::all(&app.asks)
            .into_iter()
            .find_map(|ask| match ask {
                (_, Asked::Issue(_, task, run)) => Some((task, run)),
                _ => None,
            });
        assert_eq!(asked, Some((id(11), Some(1))));
        let draft = note_draft(&results);
        give_draft(&mut app, Ok(draft.clone()));
        press(&mut app, KeyCode::Enter);
        let why = "The issue has just been drafted. Look at it first.";
        nothing_sent_yet(&mut app, why);

        let shown = screen(&mut app, size);
        for part in [
            "Open an issue from the note of task 11?",
            "In        yournook/app",
            "Anyone who can read yournook/app can read it.",
            "If the server closes the connection",
            "From a note that the agent of Nook task 11",
            "enter Open issue",
        ] {
            assert!(shown.contains(part), "{size:?} {part}: {shown}");
        }
        let mut lines = shown.lines();
        let title = lines.find(|line| line.contains("Title "));
        assert!(
            title.is_some_and(|line| line.contains("A retry can hang in the mailer")),
            "{shown}"
        );

        // The title is the first field, and the user writes another one.
        app.event(Event::Key(KeyEvent::new(
            KeyCode::Char('u'),
            KeyModifiers::CONTROL,
        )));
        type_keys(&mut app, "  Mailer retry hangs ");
        press(&mut app, KeyCode::Tab);
        type_keys(&mut app, "Also in 2.1.");
        let shown = screen(&mut app, size);
        assert!(shown.contains("Mailer retry hangs"), "{shown}");
        press(&mut app, KeyCode::Enter);

        let sent = only_request(&mut app);
        let expected = Request::OpenIssue {
            project: app.spaces.shown().project.name.clone(),
            task: id(11),
            confirmed: IssueDraft {
                title: "Mailer retry hangs".to_owned(),
                body: format!("{}Also in 2.1.", draft.body),
                ..draft.clone()
            },
        };
        assert_eq!(sent.2, expected);
        assert!(screen(&mut app, size).contains("Opening the issue…"));

        let (form, purpose, _) = sent;
        let opened = IssueOpened {
            run: 1,
            issue: issue_61(),
        };
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            Ok(Box::new(Response::IssueOpened(opened))),
        ));
        assert!(app.form.is_none());
        let said = "Opened issue #61 from the note of task 11.";
        assert_eq!(app.bottom, Bottom::done(said));

        // Once the details know of it, it is beside the note, and not opened twice.
        let mut results = results.clone();
        results.details.agent_runs[0].issue = Some(issue_61());
        give_results(&mut app, results);
        let shown = screen(&mut app, size);
        assert!(shown.contains("Issue #61"), "{shown}");
        type_keys(&mut app, "I");
        assert!(app.form.is_none());
        let twice = "Issue #61 was opened from this note already.";
        assert_eq!(app.bottom, Bottom::Wrong(twice.to_owned()));
    }
}

#[test]
fn what_stops_github_is_shown_in_the_dialog_and_what_the_user_wrote_stays() {
    let not_opened = "No issue was opened in yournook/app: ";
    for why in [
        "the GitHub CLI `gh` was not found; install it from https://cli.github.com and run \
         `gh auth login`",
        "you are not logged in to GitHub; run `gh auth login`",
        "GitHub did not answer as expected: Issues are disabled for this repo (HTTP 410)",
    ] {
        let (mut app, results) = noting((120, 34));
        type_keys(&mut app, "I");
        let draft = note_draft(&results);
        give_draft(&mut app, Ok(draft.clone()));
        screen(&mut app, (120, 34));
        write_more(&mut app);
        press(&mut app, KeyCode::Enter);
        let (form, purpose, _) = only_request(&mut app);
        let error = format!("{not_opened}{why}");
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            Err(error.clone()),
        ));

        // Nook drafts again, because the note may have an issue by now.
        give_draft(&mut app, Ok(draft.clone()));
        let shown = screen(&mut app, (120, 34));
        assert_eq!(app.form.as_ref().unwrap().error, Some(error), "{shown}");
        for part in [not_opened, "A retry can hang in the mailer now", "Mine."] {
            assert!(shown.contains(part), "{why}, {part}: {shown}");
        }
        press(&mut app, KeyCode::Enter);
        let Request::OpenIssue { confirmed, .. } = only_request(&mut app).2 else {
            panic!("another request");
        };
        assert_eq!(confirmed.title, "A retry can hang in the mailer now");
        assert_eq!(confirmed.body, format!("{}Mine.", draft.body));
    }
}

#[test]
fn a_note_that_cannot_be_drafted_says_why_and_enter_drafts_again() {
    let (mut app, results) = noting((80, 24));
    type_keys(&mut app, "I");
    give_draft(&mut app, Err("the repository has no remote on GitHub"));
    let shown = screen(&mut app, (80, 24));
    for part in [
        "The repository has no remote on GitHub",
        "Nothing was sent to GitHub.",
        "enter Try again",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    press(&mut app, KeyCode::Enter);
    assert!(
        matches!(answers::all(&app.asks)[..], [(_, Asked::Issue(..))]),
        "{:?}",
        app.asks
    );
    give_draft(&mut app, Ok(note_draft(&results)));
    assert!(screen(&mut app, (80, 24)).contains("enter Open issue"));
}

#[test]
fn a_path_in_the_home_folder_is_pointed_out_and_can_still_be_sent() {
    let (mut app, results) = noting((80, 24));
    app.here().home = Some("/Users/mika".into());
    type_keys(&mut app, "I");
    give_draft(&mut app, Ok(note_draft(&results)));
    let warning = "! It names a path in your home folder: /Users/mika/app/log.txt.";
    assert!(!screen(&mut app, (80, 24)).contains("! It names a path"));

    press(&mut app, KeyCode::Tab);
    type_keys(&mut app, "See /Users/mika/app/log.txt");
    let shown = screen(&mut app, (80, 24));
    assert!(shown.contains(warning), "{shown}");
    press(&mut app, KeyCode::Enter);
    let request = only_request(&mut app).2;
    assert!(matches!(request, Request::OpenIssue { .. }), "{request:?}");
}

#[test]
fn the_key_for_an_issue_says_why_a_task_has_no_note_to_open_one_from() {
    let overview = task(1, TaskState::NeedsReview, "why", 1);
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    render(&mut app, 120, 34);
    give_results(&mut app, results(&overview));
    type_keys(&mut app, "I");
    assert!(app.form.is_none());
    let why = "The agent of task 1 left no note.";
    assert_eq!(app.bottom, Bottom::Wrong(why.to_owned()));
    nothing_sent(&mut app);
}

/// The task with a note, whose agent ran twice. Issue #61 was opened from the note
/// of the first run, and the note of the second one has none. Its details are open.
fn noting_twice() -> App {
    let (overview, mut results) = with_a_note();
    let mut first = results.details.agent_runs[0].clone();
    first.note = Some(crate::fixtures::note("The old note"));
    first.issue = Some(issue_61());
    results.details.agent_runs[0].run = 2;
    results.details.signals[0].subject = Some(nook_protocol::event::Subject::Note { run: 2 });
    results.details.agent_runs.insert(0, first);
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, 120, 34);
    open(&mut app, results, &named);
    app
}

#[test]
fn the_key_for_an_issue_is_about_the_note_that_is_chosen_or_else_any_without_one() {
    // The note of the first run is below the one of the second.
    let mut app = noting_twice();
    type_keys(&mut app, "j");
    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains("Note of the agent  run 1"), "{shown}");
    type_keys(&mut app, "I");
    assert!(app.form.is_none(), "{shown}");
    let twice = "Issue #61 was opened from this note already.";
    assert_eq!(app.bottom, Bottom::Wrong(twice.to_owned()));

    // Below the notes is the gate, which is no note, so the one without an issue is.
    let mut app = noting_twice();
    type_keys(&mut app, "jj");
    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains("Log of test"), "{shown}");
    type_keys(&mut app, "I");
    let any_note = |ask: &Ask| matches!(answers::of(ask), (_, Asked::Issue(_, _, None)));
    assert!(app.asks.iter().any(any_note), "{:?}", app.asks);
    let shown = screen(&mut app, (120, 34));
    assert!(
        shown.contains("Drafting the issue from the note…"),
        "{shown}"
    );
}

#[test]
fn the_key_for_an_issue_on_the_board_does_not_count_a_run_without_a_note() {
    let (overview, mut results) = with_a_note();
    results.details.agent_runs[0].issue = Some(issue_61());
    let mut again = results.details.agent_runs[0].clone();
    (again.run, again.note, again.issue) = (2, None, None);
    results.details.agent_runs.push(again);
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, 120, 34);
    give_results(&mut app, results);
    type_keys(&mut app, "I");
    assert!(app.form.is_none());
    let twice = "Issue #61 was opened from this note already.";
    assert_eq!(app.bottom, Bottom::Wrong(twice.to_owned()));
}

/// Where a line with `what` is on the screen.
fn row_of(shown: &str, what: &str) -> u16 {
    let at = shown.lines().position(|line| line.contains(what));
    let at = at.unwrap_or_else(|| panic!("no {what:?} on:\n{shown}"));
    u16::try_from(at).unwrap()
}

#[test]
fn the_dialog_for_an_issue_has_no_fields_until_the_draft_is_there() {
    for draft in [None, Some("the repository has no remote on GitHub")] {
        let (mut app, _) = noting((120, 34));
        type_keys(&mut app, "I");
        if let Some(why) = draft {
            give_draft(&mut app, Err(why));
        }
        let says = match draft {
            None => "Drafting the issue from the note…",
            Some(_) => "Nothing was sent to GitHub.",
        };
        let shown = screen(&mut app, (120, 34));
        assert!(
            !shown.lines().any(|line| line.contains("│ Title ")),
            "{shown}"
        );
        // Below what it says are only the row for an error and the buttons.
        let buttons = row_of(&shown, "esc Cancel");
        assert_eq!(buttons - row_of(&shown, says), 3, "{shown}");
    }
}

#[test]
fn enter_does_nothing_while_the_issue_is_drafted() {
    let (mut app, _) = noting((120, 34));
    type_keys(&mut app, "I");
    screen(&mut app, (120, 34));
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.form.as_ref().unwrap().error, None);
    let shown = screen(&mut app, (120, 34));
    assert!(
        shown.contains("Drafting the issue from the note…"),
        "{shown}"
    );
    assert!(
        matches!(answers::all(&app.asks)[..], [(_, Asked::Issue(..))]),
        "{:?}",
        app.asks
    );
}

#[test]
fn a_draft_that_could_not_be_drawn_is_not_sent() {
    let (mut app, results) = noting((120, 34));
    type_keys(&mut app, "I");
    give_draft(&mut app, Ok(note_draft(&results)));
    render(&mut app, 12, 5);
    press(&mut app, KeyCode::Enter);
    nothing_sent_yet(
        &mut app,
        "The issue has just been drafted. Look at it first.",
    );
}

#[test]
fn the_cursor_is_in_the_field_of_an_issue_that_has_the_keys() {
    let (mut app, results) = noting((120, 34));
    type_keys(&mut app, "I");
    give_draft(&mut app, Ok(note_draft(&results)));
    let cursor = |app: &mut App| {
        let mut terminal = crate::fixtures::render_at(app, crate::fixtures::now(), (120, 34));
        let at = terminal.get_cursor_position().unwrap();
        (at, text(terminal.backend().buffer()))
    };
    let (at, shown) = cursor(&mut app);
    assert_eq!(at.y, row_of(&shown, "│ Title "), "{shown}");

    press(&mut app, KeyCode::Tab);
    let (at, shown) = cursor(&mut app);
    let text = app.hits.place(&Does::Row(crate::form::Row::Text)).unwrap();
    assert!(text.contains(at), "{at:?} {text:?} {shown}");
}

#[test]
fn a_draft_that_comes_again_leaves_the_keys_in_the_text() {
    let (mut app, results) = noting((120, 34));
    type_keys(&mut app, "I");
    let draft = note_draft(&results);
    give_draft(&mut app, Ok(draft.clone()));
    screen(&mut app, (120, 34));
    write_more(&mut app);
    press(&mut app, KeyCode::Enter);
    refuse(&mut app, "GitHub did not answer");
    give_draft(&mut app, Ok(draft.clone()));
    screen(&mut app, (120, 34));
    type_keys(&mut app, " More.");
    press(&mut app, KeyCode::Enter);
    let Request::OpenIssue { confirmed, .. } = only_request(&mut app).2 else {
        panic!("another request");
    };
    assert_eq!(confirmed.title, "A retry can hang in the mailer now");
    assert_eq!(confirmed.body, format!("{}Mine. More.", draft.body));
}

#[test]
fn the_text_of_an_issue_has_as_many_rows_as_it_needs() {
    // After 69 columns, the cursor is in a row of its own.
    let (x68, x69) = ("x".repeat(68), "x".repeat(69));
    let words = format!("{} yy zz", "x".repeat(67));
    let wide = [
        ("a\nb", 2),
        ("a\nb\n", 3),
        (&x68, 1),
        (&x69, 2),
        (&words, 2),
    ];
    let wide = wide.map(|(body, rows)| (body, rows, SIZES));
    // A dialog on a narrow screen has fewer columns: 49 of 60.
    let (x48, x49) = ("x".repeat(48), "x".repeat(49));
    let narrow = [(&x48, 1), (&x49, 2)];
    let narrow = narrow.map(|(body, rows)| (body.as_str(), rows, [(60, 24); 2]));
    for (body, rows, sizes) in wide.into_iter().chain(narrow) {
        for size in sizes {
            let (mut app, results) = noting(size);
            type_keys(&mut app, "I");
            let draft = IssueDraft {
                body: body.to_owned(),
                ..note_draft(&results)
            };
            give_draft(&mut app, Ok(draft));
            let shown = screen(&mut app, size);
            let text = app.hits.place(&Does::Row(crate::form::Row::Text)).unwrap();
            assert_eq!(text.height, rows, "{body:?} {size:?}: {shown}");
            assert!(shown.contains(&body[body.len() - 1..]), "{shown}");
        }
    }
}

#[test]
fn the_dialog_for_an_issue_keeps_its_frame_in_every_language() {
    for (language, line) in LANGUAGES {
        for size in SIZES {
            let (mut app, results) = noting(size);
            type_keys(&mut app, "I");
            let draft = IssueDraft {
                title: line.repeat(4),
                body: format!("{}\n\n{line}\n", line.repeat(9)),
                ..note_draft(&results)
            };
            give_draft(&mut app, Ok(draft));
            let buffer = render(&mut app, size.0, size.1);
            let (frame, _) = app.hits.window();
            let right = frame.right() - 1;
            let edge = buffer[(right, frame.y + 1)].symbol().to_owned();
            assert_ne!(edge, " ");
            for y in frame.y + 1..frame.bottom() - 1 {
                let symbol = buffer[(right, y)].symbol();
                assert_eq!(
                    symbol,
                    edge,
                    "{language} {size:?} row {y}: {}",
                    text(&buffer)
                );
            }
        }
    }
}

#[test]
fn the_command_for_an_issue_takes_no_text() {
    let mut app = board(TaskState::NeedsReview, (120, 34));
    type_keys(&mut app, ":issue now");
    press(&mut app, KeyCode::Enter);
    assert!(app.form.is_none());
    assert_eq!(
        app.bottom,
        Bottom::Wrong("Not a command: issue now".to_owned())
    );
}
