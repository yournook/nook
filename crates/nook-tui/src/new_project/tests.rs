use std::path::Path;

use nook_protocol::event::LeftProcess;
use nook_protocol::init::{HOW_TO_COMMIT, NookToml};
use nook_protocol::protocol::{TrialProgress, TrialStep};

use crate::app::{App, Bottom};
use crate::asker::{File, Work};
use crate::fixtures::answers::Asked;
use crate::fixtures::*;
use crate::theme::Scheme;
use crate::trial::Command;
use crate::ui::Does;

use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseEventKind};

/// How the sentence begins that is said about a file without a gate.
const HAS_NO_GATE: &str = "It has no gate, so a person";

/// What happens to a trial before the user agreed to one.
const NOTHING: [Command; 0] = [];

fn screen(app: &mut App) -> String {
    text(&render(app, 120, 34))
}

/// The number of the dialog that has asked last, and what is to happen to the file.
fn asked(app: &mut App) -> (u64, File) {
    let (form, asked) = answers::asked(app.asks.pop().expect("nothing was asked"));
    assert!(app.asks.is_empty(), "more was asked: {:?}", app.asks);
    let Asked::Project(Work::Add(folder, file)) = asked else {
        panic!("{asked:?}");
    };
    assert_eq!(folder, Path::new(HOME).join("shop/api"));
    (form, file)
}

/// The names of the kinds whose file was asked for, which then comes.
fn shows_other_kinds(app: &mut App) -> Vec<&'static str> {
    let (form, File::Show(Some(presets))) = asked(app) else {
        panic!("no other file was asked for");
    };
    let names: Vec<_> = presets.iter().map(|preset| preset.name).collect();
    app.answered(answers::offered(form, offer(&names)));
    names
}

fn is_open(app: &App) -> bool {
    app.new_project.is_some()
}

#[test]
fn the_file_for_the_recognized_kind_is_shown_and_enter_creates_just_that_one() {
    let mut app = choosing(Scheme::Plain, &["rust"]);

    assert!(app.project_form.is_none(), "it took the place of the other");
    let shown = screen(&mut app);
    for part in [
        "~/shop/api/nook.toml",
        "Nook recognized Rust",
        "[x] rust  [ ] go",
        "name = \"rust-test\"",
        "choose kinds",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    press(&mut app, KeyCode::Enter);

    let (_, file) = asked(&mut app);
    assert_eq!(file, File::Write(offer(&["rust"]).draft));
    let shown = screen(&mut app);
    assert!(shown.contains("Adding the project…"), "{shown}");
    assert!(!shown.contains("choose kinds"), "it is too late: {shown}");
    press(&mut app, KeyCode::Enter);
    type_keys(&mut app, "n ");
    assert!(app.asks.is_empty(), "it is asked for only once");
}

#[test]
fn the_user_can_choose_another_kind_and_several_of_them() {
    let mut app = choosing(Scheme::Plain, &["rust"]);

    type_keys(&mut app, " ");
    assert_eq!(shows_other_kinds(&mut app), [""; 0]);
    press(&mut app, KeyCode::Right);
    type_keys(&mut app, " ");
    assert_eq!(shows_other_kinds(&mut app), ["go"]);
    let shown = screen(&mut app);
    assert!(shown.contains("[ ] rust  [x] go"), "{shown}");
    assert!(shown.contains("go-test"), "{shown}");
    assert!(shown.contains("Nook recognized Rust"), "{shown}");
    type_keys(&mut app, "lllllll ");
    assert_eq!(shows_other_kinds(&mut app), ["go", "javascript"]);
    press(&mut app, KeyCode::Left);
    type_keys(&mut app, "hhhhhhh ");
    assert_eq!(shows_other_kinds(&mut app), ["rust", "go", "javascript"]);

    press(&mut app, KeyCode::Enter);

    let (_, file) = asked(&mut app);
    let expected = offer(&["rust", "go", "javascript"]).draft;
    assert_eq!(file, File::Write(expected));
}

#[test]
fn a_file_is_written_only_once_the_one_for_the_marked_kinds_is_shown() {
    let mut app = choosing(Scheme::Plain, &["rust"]);
    type_keys(&mut app, "l ");
    let (form, _) = asked(&mut app);

    press(&mut app, KeyCode::Enter);
    app.answered(answers::offered(form, offer(&["go"])));
    press(&mut app, KeyCode::Enter);
    assert!(app.asks.is_empty(), "the file for other kinds is late");
    let shown = screen(&mut app);
    assert!(shown.contains("rust-test"), "{shown}");

    app.answered(answers::offered(form, offer(&["rust", "go"])));
    press(&mut app, KeyCode::Enter);
    let (_, file) = asked(&mut app);
    assert_eq!(file, File::Write(offer(&["rust", "go"]).draft));
}

#[test]
fn a_click_marks_a_kind_until_the_project_is_added() {
    let mut app = choosing(Scheme::Plain, &["rust"]);
    render(&mut app, 120, 34);
    let go = app.hits.place(&Does::Pick(1)).unwrap();

    click(&mut app, (go.x, go.y));
    assert_eq!(shows_other_kinds(&mut app), ["rust", "go"]);
    type_keys(&mut app, " ");
    assert_eq!(shows_other_kinds(&mut app), ["rust"], "the keys are there");

    type_keys(&mut app, "n");
    asked(&mut app);
    click(&mut app, (go.x, go.y));
    assert!(app.asks.is_empty());
    assert!(is_open(&app));
}

#[test]
fn the_dialog_says_which_files_the_agent_can_read_a_copy_of() {
    for (kind, has_copy) in [("javascript", true), ("rust", false)] {
        let mut app = choosing(Scheme::Plain, &[kind]);

        let shown = screen(&mut app);

        let says_so = shown.contains("Git does not have .env. The worktree");
        assert_eq!(says_so, has_copy, "{shown}");
    }
}

#[test]
fn the_file_can_be_left_out_and_the_message_says_how_to_create_one() {
    let mut app = choosing(Scheme::Plain, &["rust"]);

    type_keys(&mut app, "ｎ");
    let (form, file) = asked(&mut app);
    assert_eq!(file, File::LeaveOut);
    let answer = was_added(&app, form, NookToml::Declined);
    app.answered(answer);

    assert!(!is_open(&app));
    assert_eq!(app.spaces.shown().project.as_str(), "shop");
    let said = "Added shop. It has no nook.toml. `nook init` creates one.";
    assert_eq!(app.bottom, Bottom::Message(said.to_owned()));
    assert_eq!(app.to_trial, NOTHING);
}

#[test]
fn esc_adds_nothing_and_what_comes_late_opens_nothing() {
    let mut app = choosing(Scheme::Plain, &["rust"]);
    type_keys(&mut app, " ");
    let (form, _) = asked(&mut app);

    press(&mut app, KeyCode::Esc);
    app.answered(answers::offered(form, offer(&["none"])));

    assert!(!is_open(&app));
    assert!(app.asks.is_empty());
    assert_eq!(app.spaces.iter().count(), 4);
}

#[test]
fn an_offer_for_a_dialog_that_was_closed_does_not_take_the_place_of_another_one() {
    let mut app = managing(Scheme::Plain);
    press_keys(&mut app, "\u{10}n");
    let number = app.project_form.as_ref().unwrap().number;

    app.answered(answers::offered(number + 1, offer(&["rust"])));

    assert!(app.project_form.is_some());
    assert!(!is_open(&app));
}

#[test]
fn a_refusal_is_said_in_the_dialog_and_it_can_be_tried_again() {
    let mut app = choosing(Scheme::Plain, &["rust"]);
    press(&mut app, KeyCode::Enter);
    let (form, file) = asked(&mut app);
    let refused = answers::refused(
        form,
        Asked::Project(Work::Add("/".into(), file.clone())),
        "the disk is full",
    );

    app.answered(refused);

    let shown = screen(&mut app);
    assert!(shown.contains("The disk is full"), "{shown}");
    press(&mut app, KeyCode::Enter);
    assert_eq!(asked(&mut app), (form, file));
    assert!(!screen(&mut app).contains("The disk is full"));
}

#[test]
fn a_dialog_that_was_closed_while_the_project_is_added_does_not_open_again() {
    let mut app = choosing(Scheme::Plain, &["rust"]);
    press(&mut app, KeyCode::Enter);
    let (form, _) = asked(&mut app);
    press(&mut app, KeyCode::Esc);

    let answer = was_added(&app, form, NookToml::Created("/nook.toml".into()));
    app.answered(answer);

    assert!(!is_open(&app));
    let Bottom::Message(said) = &app.bottom else {
        panic!("{:?}", app.bottom);
    };
    assert!(said.contains("Review nook.toml and commit it"), "{said}");
}

#[test]
fn the_trial_starts_only_with_y_after_the_dialog_said_that_it_runs_commands() {
    let mut app = created(Scheme::Plain, &["rust"]);
    let shown = screen(&mut app);
    for part in ["Added shop.", "runs these commands", "rust-test"] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    assert_eq!(app.spaces.shown().project.as_str(), "shop");

    press(&mut app, KeyCode::Enter);
    let control = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL);
    app.event(Event::Key(control));
    app.event(Event::Paste("y".to_owned()));
    assert_eq!(app.to_trial, NOTHING);

    type_keys(&mut app, "y");

    let number = app.new_project.as_ref().unwrap().number;
    let folder = Path::new(HOME).join("shop/api");
    assert_eq!(app.to_trial, [Command::Start { number, folder }]);
    assert!(screen(&mut app).contains("Starting the trial…"));
}

#[test]
fn a_trial_that_is_declined_runs_nothing_and_the_dialog_says_how_to_commit() {
    for decline in [KeyCode::Char('n'), KeyCode::Esc] {
        let mut app = created(Scheme::Plain, &["rust"]);

        press(&mut app, decline);

        let shown = screen(&mut app);
        for part in ["Added shop.", "nook init --try", "default branch"] {
            assert!(shown.contains(part), "{part}: {shown}");
        }
        assert!(shown.contains(HOW_TO_COMMIT), "{shown}");
        assert!(!shown.contains(HAS_NO_GATE), "{shown}");
        assert!(app.to_trial.is_empty() && app.asks.is_empty());
        press(&mut app, KeyCode::Enter);
        assert!(!is_open(&app));
    }
}

#[test]
fn a_file_without_a_gate_is_not_tried() {
    let mut app = choosing(Scheme::Plain, &["none"]);
    let shown = screen(&mut app);
    assert!(shown.contains("recognized no known kind"), "{shown}");
    assert!(shown.contains(HAS_NO_GATE), "{shown}");

    let mut app = created(Scheme::Plain, &["none"]);

    let shown = screen(&mut app);
    assert!(shown.contains(HAS_NO_GATE), "{shown}");
    assert!(shown.contains(HOW_TO_COMMIT), "{shown}");
    type_keys(&mut app, "y");
    assert_eq!(app.to_trial, NOTHING);
    assert!(is_open(&app));
    press(&mut app, KeyCode::Esc);
    assert!(!is_open(&app));
}

#[test]
fn a_trial_shows_each_step_once_and_the_output_of_a_gate_that_did_not_pass() {
    let mut app = trying(Scheme::Plain);
    let step = TrialStep::Setup;
    tells(&mut app, TrialProgress::Started { step });
    assert!(screen(&mut app).contains("the setup runs"));
    tells(&mut app, ended(TrialStep::Setup, None));
    let failed = ended(gate("test"), Some("1 failed\u{1b}[2J\n"));
    tells(&mut app, failed);
    press(&mut app, KeyCode::Enter);
    assert!(is_open(&app), "it still runs");

    let left = LeftProcess {
        pid: 4242,
        command: "java".to_owned(),
        started: None,
    };
    let over = TrialProgress::Over {
        is_stopped: false,
        left: vec![left],
    };
    tells(&mut app, over);

    let shown = screen(&mut app);
    for part in [
        "the setup passed (2.3s)",
        "the gate \"test\" did not pass: exited with code 101 (2.3s)",
        "  1 failed\\u{1b}[2J",
        "its process group: 4242 java",
        "What does not pass now fails in every task",
        HOW_TO_COMMIT,
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    assert!(!shown.contains("the setup runs"), "{shown}");
    press(&mut app, KeyCode::Enter);
    assert!(!is_open(&app));
    assert!(app.to_trial.is_empty(), "there is nothing to stop");
}

#[test]
fn a_trial_that_passed_says_so() {
    let mut app = trying(Scheme::Plain);
    tells(&mut app, ended(gate("test"), None));
    tells(&mut app, over(false));

    assert!(screen(&mut app).contains("Everything passed."));
    press(&mut app, KeyCode::Esc);
    assert!(!is_open(&app));
}

#[test]
fn a_trial_can_be_stopped_and_the_dialog_waits_until_it_is_over() {
    for stop in [KeyCode::Esc, KeyCode::Char('s')] {
        let mut app = trying(Scheme::Plain);

        press(&mut app, stop);
        assert_eq!(app.to_trial, [Command::Stop]);
        assert!(screen(&mut app).contains("Stopping the trial…"));
        type_keys(&mut app, "s");
        assert_eq!(app.to_trial.len(), 1, "it is stopped once");
        tells(&mut app, over(true));

        let shown = screen(&mut app);
        assert!(shown.contains("The trial was stopped."), "{shown}");
        assert!(shown.contains(HOW_TO_COMMIT), "{shown}");
    }
}

#[test]
fn the_dialog_can_be_closed_before_a_stopped_trial_is_over() {
    let mut app = trying(Scheme::Plain);
    let number = app.new_project.as_ref().unwrap().number;
    press(&mut app, KeyCode::Esc);

    press(&mut app, KeyCode::Esc);

    assert!(!is_open(&app));
    app.trial(number, Ok(over(true)));
    assert!(!is_open(&app));
}

#[test]
fn a_click_beside_the_dialog_does_not_stop_a_trial_but_the_cross_does() {
    let mut app = trying(Scheme::Plain);
    render(&mut app, 120, 34);
    let (_, cross) = app.hits.window();

    click(&mut app, (0, 33));
    assert_eq!(app.to_trial, NOTHING);
    click(&mut app, (cross.x, cross.y));
    assert_eq!(app.to_trial, [Command::Stop]);
    click(&mut app, (0, 33));
    assert!(is_open(&app), "it is not over");
    tells(&mut app, over(true));
    click(&mut app, (0, 33));
    assert!(!is_open(&app));
}

#[test]
fn a_trial_that_was_refused_or_lost_says_why_and_another_one_changes_nothing() {
    let mut app = trying(Scheme::Plain);
    let number = app.new_project.as_ref().unwrap().number;
    app.trial(number + 1, Err("another one".to_owned()));
    assert!(screen(&mut app).contains("Starting the trial…"));

    app.trial(number, Err("the daemon does not run".to_owned()));

    let shown = screen(&mut app);
    for part in [
        "The daemon does not run",
        "tries the gates again",
        HOW_TO_COMMIT,
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
    press(&mut app, KeyCode::Enter);
    assert!(!is_open(&app));
}

/// The first and the last of the numbered lines that are on the screen.
fn lines_shown(app: &mut App) -> (usize, usize) {
    let shown = text(&render(app, 80, 24));
    let numbers = shown.split("line ").skip(1);
    let numbers = numbers.map(|rest| rest.split_whitespace().next().unwrap());
    let numbers: Vec<usize> = numbers.map(|it| it.parse().unwrap()).collect();
    (numbers[0], *numbers.last().unwrap())
}

#[test]
fn a_long_text_scrolls_and_that_of_a_trial_follows_its_end_until_the_user_scrolls() {
    let mut app = trying(Scheme::Plain);
    let lines = |count| ended(gate("test"), Some(&numbered("line", count)));
    tells(&mut app, lines(90));
    let (first, last) = lines_shown(&mut app);
    assert_eq!(last, 90);

    press(&mut app, KeyCode::Up);
    assert_eq!(lines_shown(&mut app), (first - 1, 89));
    type_keys(&mut app, "k");
    assert_eq!(lines_shown(&mut app), (first - 2, 88));
    tells(&mut app, lines(95));
    assert_eq!(lines_shown(&mut app), (first - 2, 88), "it stays");
    press(&mut app, KeyCode::PageUp);
    assert_eq!(lines_shown(&mut app), (first - 12, 78));
    mouse(&mut app, MouseEventKind::ScrollUp, (40, 12));
    assert_eq!(lines_shown(&mut app), (first - 15, 75));
    mouse(&mut app, MouseEventKind::ScrollDown, (40, 12));
    press(&mut app, KeyCode::PageDown);
    press(&mut app, KeyCode::Down);
    type_keys(&mut app, "j");
    assert_eq!(lines_shown(&mut app), (first, 90));

    for _ in 0..3 {
        press(&mut app, KeyCode::PageDown);
    }
    assert_eq!(lines_shown(&mut app).1, 95);
    tells(&mut app, lines(99));
    assert_eq!(lines_shown(&mut app).1, 99, "it follows again");
}

#[test]
fn the_file_for_other_kinds_is_shown_from_its_beginning() {
    let mut app = choosing(Scheme::Plain, &["rust"]);
    let begins = |app: &mut App| text(&render(app, 80, 24)).contains("# How nook works");
    assert!(begins(&mut app));
    press(&mut app, KeyCode::PageDown);
    assert!(!begins(&mut app));

    type_keys(&mut app, " ");
    shows_other_kinds(&mut app);
    assert!(begins(&mut app));

    press(&mut app, KeyCode::PageDown);
    assert!(!begins(&mut app));
    press(&mut app, KeyCode::Char('l'));
    type_keys(&mut app, " ");
    shows_other_kinds(&mut app);
    press(&mut app, KeyCode::PageDown);
    press(&mut app, KeyCode::Enter);
    let (form, _) = asked(&mut app);
    let answer = was_added(&app, form, NookToml::Created("/nook.toml".into()));
    app.answered(answer);
    assert!(begins(&mut app), "also when it is offered to be tried");
}

#[test]
fn a_file_that_does_not_fit_says_how_many_rows_are_above_and_below() {
    let mut app = choosing(Scheme::Plain, &["rust"]);
    let mut hidden = || {
        let screen = text(&render(&mut app, 80, 24));
        press(&mut app, KeyCode::Down);
        let (_, rest) = screen.split_once("↑ ").expect(&screen);
        let (above, rest) = rest.split_once("  ↓ ").expect(&screen);
        let (below, _) = rest.split_once(" more").expect(&screen);
        [above, below].map(|rows| rows.parse::<usize>().unwrap())
    };
    let [above, below] = hidden();
    assert!(above == 0 && below > 2, "{below}");
    assert_eq!(hidden(), [1, below - 1]);
    assert_eq!(hidden(), [2, below - 2]);
}
