use std::path::Path;

use nook_protocol::init::{HOW_TO_COMMIT, NookToml};

use crate::app::{App, Bottom};
use crate::asker::{File, Work};
use crate::fixtures::answers::Asked;
use crate::fixtures::*;
use crate::theme::Scheme;
use crate::ui::Does;

use ratatui::crossterm::event::{KeyCode, MouseEventKind};

/// How the sentence begins that is said about a file without a gate.
const HAS_NO_GATE: &str = "It has no gate, so a person";

fn screen(app: &mut App) -> String {
    text(&render(app, 120, 34))
}

/// The number of the dialog that has asked last, and what is to happen to the file.
fn asked(app: &mut App) -> (u64, File) {
    let (form, asked) = answers::asked(app.asks.pop().expect("nothing was asked"));
    assert!(app.asks.is_empty(), "more was asked: {:?}", app.asks);
    let Asked::Project(Work::Add(_, folder, file)) = asked else {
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
    assert_eq!(app.spaces.shown().project.name.as_str(), "shop");
    let said = "Added shop. It has no nook.toml. `nook init` creates one.";
    assert_eq!(app.bottom, Bottom::Message(said.to_owned()));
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
        Asked::Project(Work::Add(MachineId::FIRST, "/".into(), file.clone())),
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
fn once_the_file_is_written_the_dialog_says_how_to_commit_it() {
    for close in [KeyCode::Enter, KeyCode::Esc] {
        let mut app = created(Scheme::Plain, &["rust"]);

        assert_eq!(app.spaces.shown().project.name.as_str(), "shop");
        let shown = screen(&mut app);
        for part in ["Added shop.", "default branch", HOW_TO_COMMIT] {
            assert!(shown.contains(part), "{part}: {shown}");
        }
        assert!(!shown.contains(HAS_NO_GATE), "{shown}");
        press(&mut app, close);
        assert!(!is_open(&app));
    }
}

#[test]
fn a_file_without_a_gate_says_so_before_and_after_it_is_written() {
    let mut app = choosing(Scheme::Plain, &["none"]);
    let shown = screen(&mut app);
    assert!(shown.contains("recognized no known kind"), "{shown}");
    assert!(shown.contains(HAS_NO_GATE), "{shown}");

    let mut app = created(Scheme::Plain, &["none"]);

    let shown = screen(&mut app);
    assert!(shown.contains(HAS_NO_GATE), "{shown}");
    assert!(shown.contains(HOW_TO_COMMIT), "{shown}");
}

#[test]
fn a_click_beside_the_dialog_or_on_its_cross_closes_it() {
    for is_beside in [true, false] {
        let mut app = created(Scheme::Plain, &["rust"]);
        render(&mut app, 120, 34);
        let (_, cross) = app.hits.window();
        let place = if is_beside {
            (0, 33)
        } else {
            (cross.x, cross.y)
        };

        click(&mut app, place);

        assert!(!is_open(&app));
    }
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
}

/// How many rows of the file are above and below those that are shown.
fn hidden(app: &mut App) -> (usize, usize) {
    let screen = text(&render(app, 80, 24));
    let (_, rest) = screen.split_once("↑ ").expect(&screen);
    let (above, rest) = rest.split_once("  ↓ ").expect(&screen);
    let (below, _) = rest.split_once(" more").expect(&screen);
    (above.parse().unwrap(), below.parse().unwrap())
}

#[test]
fn a_file_that_does_not_fit_scrolls_and_says_how_many_rows_are_above_and_below() {
    let mut app = choosing(Scheme::Plain, &["rust", "go", "javascript"]);
    let (above, all) = hidden(&mut app);
    assert!(above == 0 && all > 14, "{all}");
    for (key, first) in [
        (KeyCode::Down, 1),
        (KeyCode::Char('j'), 2),
        (KeyCode::PageDown, 12),
        (KeyCode::Up, 11),
        (KeyCode::Char('k'), 10),
        (KeyCode::PageUp, 0),
        (KeyCode::Up, 0),
    ] {
        press(&mut app, key);
        assert_eq!(hidden(&mut app), (first, all - first), "{key:?}");
    }
    mouse(&mut app, MouseEventKind::ScrollDown, (40, 12));
    assert_eq!(hidden(&mut app), (3, all - 3));
    mouse(&mut app, MouseEventKind::ScrollUp, (40, 12));
    assert_eq!(hidden(&mut app), (0, all));

    for _ in 0..all {
        press(&mut app, KeyCode::PageDown);
    }
    let _ = hidden(&mut app);
    press(&mut app, KeyCode::Up);
    assert_eq!(hidden(&mut app), (all - 1, 1), "it stops at the end");
}
