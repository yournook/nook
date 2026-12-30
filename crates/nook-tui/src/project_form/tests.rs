use crate::fixtures::answers::Asked;
use crate::ui::Does;
use std::path::{Path, PathBuf};

use nook_core::init::NookToml;
use nook_core::project::{DisplayName, Project};
use nook_core::protocol::{Response, Snapshot};
use nook_core::task::TaskState;
use ratatui::crossterm::event::{KeyCode, MouseEventKind};

use super::{Added, Change, Changed, How, PATH_HINT, ProjectForm, Row, name_of, path_of};
use crate::app::{App, Bottom, Update};
use crate::asker::{Ask, File, Then, Work};
use crate::fixtures::*;
use crate::project_group::Entry;
use crate::theme::Scheme;

/// That the repository in `folder` is added once its `nook.toml` was shown.
fn wanted(folder: PathBuf) -> Work {
    Work::Add(folder, File::Show(None))
}

fn erase(app: &mut App, count: usize) {
    for _ in 0..count {
        press(app, KeyCode::Backspace);
    }
}

fn shown(app: &App) -> &str {
    app.spaces.shown().project.as_str()
}

fn form(app: &App) -> &ProjectForm {
    app.project_form.as_ref().expect("a dialog is open")
}

/// The list has the keys and `n` opened the dialog that adds a project, which
/// found the repositories of the design.
fn adding() -> App {
    let mut app = managing(Scheme::Plain);
    type_keys(&mut app, "\u{10}n");
    let Some((form, Asked::Repositories)) = app.asks.pop().map(answers::asked) else {
        panic!("the repositories were not asked for");
    };
    app.answered(answers::repositories(form, Ok(repositories())));
    app
}

/// The list has the keys on the shown project, and `key` opened its dialog.
fn about(key: char) -> App {
    let mut app = managing(Scheme::Plain);
    type_keys(&mut app, &format!("\u{10}{key}"));
    // `may_form` has the tests of what this dialog asks about the lead.
    app.asks
        .retain(|ask| !matches!(ask.then, Then::LeadMay { .. }));
    app
}

fn written(app: &App) -> String {
    form(app).field.text().to_owned()
}

fn rows(app: &App) -> Vec<String> {
    let form = form(app);
    let rows = form.rows();
    rows.into_iter()
        .map(|row| form.texts(row).1.to_owned())
        .collect()
}

/// What the thread was asked to do.
fn work(app: &mut App) -> Work {
    let asks = std::mem::take(&mut app.asks);
    match <[Ask; 1]>::try_from(asks).map(|[ask]| answers::asked(ask)) {
        Ok((_, Asked::Project(work))) => work,
        Ok(_) => panic!("something else was asked"),
        Err(asks) => panic!("{} asks, not one", asks.len()),
    }
}

/// The projects of the app as the registry would list them, each with its label, but
/// not the project `without`. An empty `without` leaves none out.
fn listed(app: &App, without: &str) -> Vec<(Project, String)> {
    let all = app.spaces.iter();
    let all = all.filter(|space| space.project.as_str() != without);
    all.map(|space| {
        let display_name = space.label.parse::<DisplayName>().unwrap();
        let project = Project {
            display_name,
            ..project(space.project.as_str())
        };
        (project, space.label.clone())
    })
    .collect()
}

fn answer(app: &mut App, change: Change, result: Result<Changed, String>) {
    let form = app.project_form.as_ref().map_or(0, |form| form.number);
    app.answered(answers::project_changed(form, change, result));
}

fn removed(app: &mut App, which: &str) {
    let projects = listed(app, which);
    let done = Changed {
        projects,
        ..Changed::default()
    };
    answer(app, Change::Remove(name(which)), Ok(done));
}

fn said(app: &App) -> String {
    match &app.bottom {
        Bottom::Message(said) | Bottom::Done { text: said, .. } | Bottom::Wrong(said) => {
            said.clone()
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn typing_narrows_the_repositories_by_their_name_and_their_path() {
    let mut app = adding();
    assert_eq!(rows(&app).len(), 6);

    type_keys(&mut app, "api");
    assert_eq!(rows(&app), ["~/shop/api", "~/blog/api"]);

    type_keys(&mut app, "x");
    assert_eq!(rows(&app), Vec::<String>::new());
    erase(&mut app, 4);
    assert_eq!(rows(&app).len(), 6);

    type_keys(&mut app, "BLOG");
    assert_eq!(rows(&app), ["~/blog/api"], "case does not matter");
    erase(&mut app, 4);
    type_keys(&mut app, "work/pr");
    assert_eq!(
        rows(&app),
        ["~/work/price-importer"],
        "the path is searched"
    );
}

#[test]
fn the_choice_moves_with_the_arrows_and_stops_at_the_ends() {
    let mut app = adding();
    press(&mut app, KeyCode::Up);
    assert_eq!(form(&app).at(6), 0);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Down);
    assert_eq!(form(&app).at(6), 2);
    for _ in 0..10 {
        press(&mut app, KeyCode::Down);
    }
    assert_eq!(form(&app).at(6), 5);
    press(&mut app, KeyCode::Enter);

    let Work::Add(path, _) = work(&mut app) else {
        panic!("a repository was not added");
    };
    assert_eq!(path, Path::new(HOME).join("work/price-importer"));
}

#[test]
fn a_path_that_is_written_is_offered_as_the_last_row_and_is_what_enter_sends() {
    let mut app = adding();

    type_keys(&mut app, "/code/shop");

    assert_eq!(rows(&app), ["/code/shop"]);
    assert_eq!(form(&app).rows(), [Row::Typed]);
    press(&mut app, KeyCode::Enter);
    assert_eq!(work(&mut app), wanted(PathBuf::from("/code/shop")));
    assert!(
        form(&app).sending,
        "the dialog stays until the answer comes"
    );
}

#[test]
fn a_written_path_comes_after_the_repositories_that_match_it() {
    let mut app = adding();

    type_keys(&mut app, "~/src/b");

    assert_eq!(rows(&app), ["~/src/billing", "~/src/b"]);
    assert_eq!(form(&app).at(2), 1, "what was written is taken");
    press(&mut app, KeyCode::Up);
    press(&mut app, KeyCode::Enter);
    assert_eq!(work(&mut app), wanted(Path::new(HOME).join("src/billing")));
}

#[test]
fn a_tilde_becomes_the_home_directory_and_a_relative_path_is_refused() {
    let home = Some(Path::new(HOME));
    assert_eq!(path_of("~", home), Ok(PathBuf::from(HOME)));
    assert_eq!(path_of("~/a/b", home), Ok(Path::new(HOME).join("a/b")));
    assert_eq!(path_of("  /a/b  ", home), Ok(PathBuf::from("/a/b")));
    assert_eq!(path_of("a/b", home), Err(PATH_HINT.to_owned()));
    assert_eq!(path_of("~other/b", home), Err(PATH_HINT.to_owned()));
    assert_eq!(path_of("", home), Err(PATH_HINT.to_owned()));
    assert!(path_of("~/a", None).is_err());
    assert_eq!(path_of("/a", None), Ok(PathBuf::from("/a")));

    let mut app = adding();
    type_keys(&mut app, "~/code/shop");
    press(&mut app, KeyCode::Enter);
    assert_eq!(work(&mut app), wanted(Path::new(HOME).join("code/shop")));
}

#[test]
fn a_relative_path_is_not_offered_and_enter_says_how_a_path_begins() {
    let mut app = adding();
    type_keys(&mut app, "zzz");
    assert_eq!(rows(&app), Vec::<String>::new());

    press(&mut app, KeyCode::Enter);

    assert!(app.asks.is_empty());
    let error = form(&app).error.clone().unwrap();
    assert!(error.ends_with(PATH_HINT), "{error}");
    assert!(!form(&app).sending);
    let screen = text(&render(&mut app, 120, 34));
    assert!(screen.contains(&error), "{screen}");
    assert!(
        screen.contains(&format!("Nothing found. {PATH_HINT}")),
        "{screen}"
    );
    // Writing again takes the error away.
    type_keys(&mut app, "/");
    assert_eq!(form(&app).error, None);
}

#[test]
fn the_name_of_a_written_path_is_the_name_of_its_folder() {
    assert_eq!(name_of("/code/shop"), "shop");
    assert_eq!(name_of("~/code/shop/"), "shop");
    assert_eq!(name_of("~"), "~");
}

#[test]
fn the_repositories_that_could_not_be_found_say_why_and_a_path_can_still_be_written() {
    let mut app = managing(Scheme::Plain);
    type_keys(&mut app, "\u{10}n");
    let Some((number, Asked::Repositories)) = app.asks.pop().map(answers::asked) else {
        panic!("the repositories were not asked for");
    };
    app.answered(answers::repositories(
        number,
        Err("the home directory is not known".to_owned()),
    ));
    let screen = text(&render(&mut app, 120, 34));
    assert!(
        screen.contains("The home directory is not known"),
        "{screen}"
    );

    type_keys(&mut app, "/code/shop");
    press(&mut app, KeyCode::Enter);

    assert_eq!(work(&mut app), wanted(PathBuf::from("/code/shop")));
}

#[test]
fn the_rename_dialog_has_the_name_and_not_the_label_and_a_path_below() {
    let mut app = projects_app(
        Scheme::Plain,
        &[
            ("app", "shop (/code/app)", Vec::new()),
            ("api", "api", Vec::new()),
        ],
    );
    type_keys(&mut app, "\u{10}e");

    assert_eq!(written(&app), "app");
    assert_eq!(form(&app).label, "shop (/code/app)");
    let screen = text(&render(&mut app, 120, 34));
    assert!(screen.contains("Project shop (/code/app)"), "{screen}");
    assert!(screen.contains("/code/app"), "{screen}");
}

#[test]
fn the_arrows_move_in_the_name_while_it_has_the_keys() {
    let mut app = about('e');
    let name = written(&app);
    for code in [KeyCode::Left, KeyCode::Left, KeyCode::Right] {
        press(&mut app, code);
    }
    type_keys(&mut app, "x");
    let (before, last) = name.split_at(name.len() - 1);
    assert_eq!(written(&app), format!("{before}x{last}"));
}

/// The lines that the dialog can do without leave it only while there is no room for them.
#[test]
fn the_dialog_of_a_project_has_the_whole_height_until_all_of_it_fits() {
    let rows = |height| {
        let mut app = about('e');
        let screen = text(&render(&mut app, 120, height));
        let row = |part: &str| screen.lines().position(|line| line.contains(part)).unwrap();
        row(&format!("╰{}╯", "─".repeat(62))) - row("─ Project app ─") + 1
    };
    let whole = rows(40);
    for height in 12..=24 {
        assert_eq!(rows(height), whole.min(height.into()), "{height}");
    }
}

#[test]
fn a_name_that_is_refused_shows_why_and_the_same_name_just_closes() {
    let mut app = about('e');
    for _ in 0..3 {
        press(&mut app, KeyCode::Backspace);
    }
    type_keys(&mut app, "  ");

    press(&mut app, KeyCode::Enter);

    assert!(app.asks.is_empty());
    let error = form(&app).error.clone().unwrap();
    assert!(error.contains("blank"), "{error}");
    let screen = text(&render(&mut app, 120, 34));
    assert!(screen.contains("it is blank"), "{screen}");

    let mut app = about('e');
    press(&mut app, KeyCode::Enter);
    assert!(app.project_form.is_none() && app.asks.is_empty());
    assert!(app.list_has_keys(), "the list keeps the keys");
}

#[test]
fn a_new_name_is_sent_with_the_project_it_is_for() {
    let mut app = about('e');
    for _ in 0..3 {
        press(&mut app, KeyCode::Backspace);
    }
    type_keys(&mut app, "shop");

    press(&mut app, KeyCode::Enter);

    let display_name: DisplayName = "shop".parse().unwrap();
    let renames = Work::Arrange(name("app"), Some(display_name), None);
    assert_eq!(work(&mut app), renames);
}

#[test]
fn nothing_can_be_asked_twice_while_the_answer_has_not_come() {
    let mut app = about('D');
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Down);
    type_keys(&mut app, "x");
    assert_eq!(work(&mut app), Work::Remove(name("app")));

    let mut app = about('e');
    press(&mut app, KeyCode::Char('x'));
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Char('y'));
    press(&mut app, KeyCode::Enter);
    assert_eq!(written(&app), "appx", "nothing is written while it is sent");
    assert_eq!(app.asks.len(), 1);

    let mut app = adding();
    type_keys(&mut app, "/a");
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    app.paste_into_project_form("bc");
    assert_eq!(app.asks.len(), 1);
    assert_eq!(written(&app), "/a");
}

#[test]
fn while_one_of_these_dialogs_is_open_no_key_reaches_the_list_or_the_board() {
    for open in ["\u{10}n", "\u{10}e", "\u{10}D"] {
        let mut app = managing(Scheme::Plain);
        render(&mut app, 132, 40);
        type_keys(&mut app, open);
        app.asks.clear();
        let before = shown(&app).to_owned();
        let selected = app.spaces.shown().selected;

        for key in "jk123wbqnDeh\t ".chars() {
            press(&mut app, KeyCode::Char(key));
        }
        for code in [
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Tab,
            KeyCode::PageDown,
        ] {
            press(&mut app, code);
        }
        assert!(app.project_form.is_some(), "{open}");
        assert_eq!(shown(&app), before, "{open}");
        assert_eq!(app.spaces.shown().selected, selected, "{open}");
        assert!(!app.leave, "{open}");
        assert!(!matches!(app.bottom, Bottom::Leave(_)), "{open}");
        assert!(app.list_has_keys(), "{open}");
        assert!(app.form.is_none() && app.details.is_none(), "{open}");
        assert!(app.to_session.is_empty(), "{open}");
    }
}

#[test]
fn escape_cancels_each_dialog_and_the_list_keeps_the_keys() {
    for open in ["\u{10}n", "\u{10}e", "\u{10}D"] {
        let mut app = managing(Scheme::Plain);
        type_keys(&mut app, open);
        app.asks.clear();

        press(&mut app, KeyCode::Esc);

        assert!(app.project_form.is_none(), "{open}");
        assert!(app.asks.is_empty(), "{open}");
        assert!(app.list_has_keys(), "{open}");
        assert_eq!(app.bottom, Bottom::Keys, "{open}");
    }
}

#[test]
fn the_cross_cancels_and_a_click_beside_a_dialog_with_text_says_what_would_be_lost() {
    let mut app = adding();
    render(&mut app, 120, 34);
    let (_, cross) = app.hits.window();
    let outside = (0, 33);
    type_keys(&mut app, "/code");

    click(&mut app, outside);

    assert!(app.project_form.is_some());
    let screen = text(&render(&mut app, 120, 34));
    assert!(screen.contains("Still open"), "{screen}");
    click(&mut app, (cross.x, cross.y));
    assert!(app.project_form.is_none());

    let mut app = adding();
    render(&mut app, 120, 34);
    click(&mut app, outside);
    assert!(
        app.project_form.is_none(),
        "without text a click beside it closes it"
    );
}

#[test]
fn a_click_on_a_repository_adds_it_and_the_wheel_moves_the_choice() {
    let mut app = adding();
    render(&mut app, 120, 34);
    let area = app.hits.place(&Does::Pick(2)).unwrap();

    click(&mut app, (area.x + 2, area.y));

    let Work::Add(path, _) = work(&mut app) else {
        panic!("a repository was not added");
    };
    assert_eq!(path, Path::new(HOME).join("src/billing"));

    let mut app = adding();
    render(&mut app, 120, 34);
    for kind in [
        MouseEventKind::ScrollDown,
        MouseEventKind::ScrollDown,
        MouseEventKind::ScrollUp,
    ] {
        mouse(&mut app, kind, (30, 12));
    }
    assert_eq!(form(&app).at(6), 1);
}

#[test]
fn a_refusal_stays_in_the_dialog_and_it_can_be_tried_again() {
    let mut app = about('D');
    press(&mut app, KeyCode::Enter);
    assert!(form(&app).sending);

    answer(
        &mut app,
        Change::Remove(name("app")),
        Err("task 3 is running".to_owned()),
    );

    assert!(!form(&app).sending);
    assert_eq!(form(&app).error.as_deref(), Some("Task 3 is running"));
    assert!(text(&render(&mut app, 120, 34)).contains("Task 3 is running"));
    assert_eq!(app.spaces.iter().count(), 4, "the project stays");
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    assert_eq!(work(&mut app), Work::Remove(name("app")));
}

#[test]
fn a_project_that_is_removed_leaves_the_list_with_the_keys_on_the_one_that_takes_its_place() {
    let mut app = about('D');
    let api = app.spaces.by_project(&name("api"));
    let api_chose = api.and_then(|space| space.selected);
    press(&mut app, KeyCode::Enter);
    app.asks.clear();

    removed(&mut app, "app");

    assert!(app.project_form.is_none());
    assert_eq!(shown(&app), "api");
    assert!(app.list_has_keys());
    assert_eq!(
        app.bottom,
        Bottom::done("Removed app from nook. Its repository is as it was.")
    );
    assert!(app.spaces.by_project(&name("app")).is_none());
    assert_eq!(app.spaces.shown().selected, api_chose);
    // `esc` goes where `enter` goes: there is no project from before any more.
    press(&mut app, KeyCode::Esc);
    assert!(!app.list_has_keys());
    assert_eq!(shown(&app), "api");
}

#[test]
fn a_project_in_the_middle_that_is_removed_keeps_the_choice_of_the_others() {
    let mut app = managing(Scheme::Plain);
    let chosen = app
        .spaces
        .by_project(&name("docs"))
        .map(|space| space.selected);
    type_keys(&mut app, "\u{10}jjD");
    assert_eq!(form(&app).label, "website");
    press(&mut app, KeyCode::Enter);
    app.asks.clear();

    removed(&mut app, "website");

    assert_eq!(shown(&app), "docs");
    assert!(app.list_has_keys());
    let labels: Vec<_> = app
        .spaces
        .iter()
        .map(|space| space.label.as_str())
        .collect();
    assert_eq!(labels, ["app", "api", "docs"]);
    assert_eq!(
        app.spaces
            .by_project(&name("docs"))
            .map(|space| space.selected),
        chosen
    );
    // The project from before is where `esc` goes.
    press(&mut app, KeyCode::Esc);
    assert!(!app.list_has_keys());
    assert_eq!(shown(&app), "app");
}

#[test]
fn the_project_from_before_that_is_removed_makes_escape_act_like_enter() {
    let mut app = managing(Scheme::Plain);
    type_keys(&mut app, "\u{10}j");
    assert_eq!(app.choosing, Some(Entry::Project(name("app"))));
    // The dialog is open and the project from before is removed meanwhile.
    type_keys(&mut app, "D");
    press(&mut app, KeyCode::Enter);
    app.asks.clear();
    let done = Changed {
        projects: listed(&app, "app"),
        ..Changed::default()
    };
    answer(&mut app, Change::Remove(name("app")), Ok(done));

    assert_eq!(shown(&app), "api");
    assert_eq!(app.choosing, Some(Entry::Project(name("api"))));
    press(&mut app, KeyCode::Esc);
    assert!(!app.list_has_keys());
    assert!(!matches!(app.bottom, Bottom::Leave(_)));
}

#[test]
fn the_last_project_that_is_removed_leaves_the_screen_without_a_project() {
    let mut app = projects_app(Scheme::Plain, &[("app", "app", Vec::new())]);
    type_keys(&mut app, "\u{10}D");
    press(&mut app, KeyCode::Enter);
    app.asks.clear();

    removed(&mut app, "app");

    assert!(app.spaces.is_empty() && app.list_has_keys());
    let screen = text(&render(&mut app, 120, 34));
    assert!(screen.contains("No projects yet. n adds one."), "{screen}");
    assert!(
        screen.contains("Removed app from nook. Its repository is as it was."),
        "{screen}"
    );
    press(&mut app, KeyCode::Char('D'));
    press(&mut app, KeyCode::Char('e'));
    assert!(app.project_form.is_none(), "there is nothing to change");
    press(&mut app, KeyCode::Char('n'));
    assert!(app.project_form.is_some());
}

#[test]
fn what_was_open_for_a_project_that_is_removed_is_gone() {
    let mut app = managing(Scheme::Plain);
    render(&mut app, 132, 40);
    type_keys(&mut app, "\u{10}D");
    press(&mut app, KeyCode::Enter);
    app.asks.clear();
    app.bottom = Bottom::Keys;

    removed(&mut app, "app");

    assert!(app.details.is_none() && app.talk.is_none() && app.closed.is_none());
    assert!(app.form.is_none());
    assert_eq!(app.search, None);
}

#[test]
fn an_answer_for_a_dialog_that_was_closed_meanwhile_is_told_at_the_bottom() {
    let mut app = about('D');
    press(&mut app, KeyCode::Enter);
    app.asks.clear();
    let number = form(&app).number;
    press(&mut app, KeyCode::Esc);
    assert!(app.project_form.is_none());

    let done = Changed {
        projects: listed(&app, "app"),
        ..Changed::default()
    };
    app.answered(answers::project_changed(
        number,
        Change::Remove(name("app")),
        Ok(done),
    ));

    assert_eq!(app.spaces.iter().count(), 3);
    assert_eq!(
        said(&app),
        "Removed app from nook. Its repository is as it was."
    );

    let mut app = about('D');
    press(&mut app, KeyCode::Enter);
    app.asks.clear();
    let number = form(&app).number;
    press(&mut app, KeyCode::Esc);
    app.answered(answers::project_changed(
        number,
        Change::Remove(name("app")),
        Err("task 3 is running".to_owned()),
    ));
    assert_eq!(said(&app), "app was not removed: task 3 is running");
    assert_eq!(app.spaces.iter().count(), 4);
}

#[test]
fn an_answer_for_another_dialog_does_not_close_the_one_that_is_open() {
    let mut app = about('e');
    let other = form(&app).number + 10;

    app.answered(answers::project_changed(
        other,
        Change::Remove(name("api")),
        Err("task 3 is running".to_owned()),
    ));

    assert!(app.project_form.is_some());
    assert_eq!(form(&app).error, None);
    app.answered(answers::repositories(other, Ok(repositories())));
    assert!(form(&app).found.is_none());
}

#[test]
fn a_name_that_is_changed_shows_in_the_list_and_the_labels_of_the_others_follow() {
    let mut app = about('e');
    for _ in 0..3 {
        press(&mut app, KeyCode::Backspace);
    }
    type_keys(&mut app, "api");
    press(&mut app, KeyCode::Enter);
    app.asks.clear();
    let renamed = Project {
        display_name: "api".parse().unwrap(),
        ..project("app")
    };
    let projects = vec![
        (renamed, "api (/code/app)".to_owned()),
        (project("api"), "api (/code/api)".to_owned()),
        (project("website"), "website".to_owned()),
        (project("docs"), "docs".to_owned()),
    ];
    let done = Changed {
        projects,
        is_renamed: true,
        ..Changed::default()
    };

    answer(&mut app, Change::Rename(name("app")), Ok(done));

    assert!(app.project_form.is_none());
    assert!(app.list_has_keys(), "the list keeps the keys");
    assert_eq!(shown(&app), "app");
    assert_eq!(said(&app), "The project is now called api.");
    let screen = text(&render(&mut app, 132, 40));
    assert!(screen.contains("api (/code/app)"), "{screen}");
    assert!(screen.contains("api (/code/api)"), "{screen}");
}

fn added(how: How, nook_toml: Result<NookToml, String>) -> Added {
    Added {
        project: name("shop"),
        how,
        nook_toml,
        kind_hints: Vec::new(),
    }
}

fn adds(app: &mut App, added: Added) {
    let mut projects = listed(app, "");
    projects.push((project("shop"), "shop".to_owned()));
    let done = Changed {
        projects,
        added: Some(added),
        ..Changed::default()
    };
    answer(app, Change::Add, Ok(done));
}

#[test]
fn a_project_that_is_added_shows_its_board_with_the_keys_and_says_to_review_nook_toml() {
    let mut app = adding();
    type_keys(&mut app, "/code/shop");
    press(&mut app, KeyCode::Enter);
    app.asks.clear();

    let created = NookToml::Created(PathBuf::from("/code/shop/nook.toml"));
    adds(&mut app, added(How::New, Ok(created)));

    assert!(app.project_form.is_none());
    assert_eq!(shown(&app), "shop");
    assert!(!app.list_has_keys(), "the board has the keys");
    assert_eq!(
        said(&app),
        "Added shop. Review nook.toml and commit it to the default branch. \
         Nook reads it only from there."
    );
    assert_eq!(app.to_follow.len(), 1, "its board is followed");
    assert_eq!(app.to_follow[0].project, name("shop"));
}

#[test]
fn a_project_that_is_added_says_nothing_more_when_nook_toml_was_there() {
    let mut app = adding();
    press(&mut app, KeyCode::Enter);
    app.asks.clear();

    let kept = NookToml::Kept(PathBuf::from("/code/shop/nook.toml"));
    adds(&mut app, added(How::New, Ok(kept)));

    assert_eq!(said(&app), "Added shop.");
}

#[test]
fn a_project_that_is_added_says_which_agent_has_no_kind() {
    let mut app = adding();
    press(&mut app, KeyCode::Enter);
    app.asks.clear();

    let kept = NookToml::Kept(PathBuf::from("/code/shop/nook.toml"));
    let added = Added {
        kind_hints: vec!["add the kind of main".to_owned()],
        ..added(How::New, Ok(kept))
    };
    adds(&mut app, added);

    assert_eq!(said(&app), "Added shop. Note: add the kind of main.");
}

#[test]
fn a_project_that_is_added_again_says_its_tasks_are_back() {
    let mut app = adding();
    press(&mut app, KeyCode::Enter);
    app.asks.clear();

    adds(&mut app, added(How::Again, Ok(NookToml::NotNeeded)));

    assert_eq!(said(&app), "Added shop again. Its tasks are back.");
}

#[test]
fn a_project_that_was_in_the_list_is_shown_and_not_added_twice() {
    let mut app = adding();
    press(&mut app, KeyCode::Enter);
    app.asks.clear();
    let done = Changed {
        projects: listed(&app, ""),
        added: Some(Added {
            project: name("docs"),
            how: How::Already,
            nook_toml: Ok(NookToml::NotNeeded),
            kind_hints: Vec::new(),
        }),
        ..Changed::default()
    };

    answer(&mut app, Change::Add, Ok(done));

    assert_eq!(shown(&app), "docs");
    assert!(!app.list_has_keys());
    assert_eq!(said(&app), "docs is already in the list.");
    assert!(app.to_follow.is_empty());
    assert_eq!(app.spaces.iter().count(), 4);
}

#[test]
fn a_project_whose_nook_toml_could_not_be_written_is_added_and_the_message_says_what_failed() {
    let mut app = adding();
    press(&mut app, KeyCode::Enter);
    app.asks.clear();

    adds(
        &mut app,
        added(How::New, Err("permission denied".to_owned())),
    );

    assert_eq!(shown(&app), "shop");
    assert_eq!(
        app.bottom,
        Bottom::Wrong("Added shop. Writing nook.toml failed: permission denied".to_owned())
    );
}

#[test]
fn a_project_that_is_added_after_its_dialog_was_closed_is_told_and_the_keys_stay() {
    let mut app = adding();
    press(&mut app, KeyCode::Enter);
    app.asks.clear();
    let number = form(&app).number;
    press(&mut app, KeyCode::Esc);
    let mut projects = listed(&app, "");
    projects.push((project("shop"), "shop".to_owned()));
    let done = Changed {
        projects,
        added: Some(added(How::New, Ok(NookToml::NotNeeded))),
        ..Changed::default()
    };

    app.answered(answers::project_changed(number, Change::Add, Ok(done)));

    assert_eq!(shown(&app), "app");
    assert!(app.list_has_keys());
    assert_eq!(said(&app), "Added shop.");
    assert_eq!(app.spaces.iter().count(), 5);
    assert_eq!(app.to_follow.len(), 1);
}

#[test]
fn a_project_that_is_added_without_one_before_is_shown() {
    let mut app = crate::fixtures::no_project(Scheme::Plain);
    type_keys(&mut app, "n");
    app.asks.clear();
    type_keys(&mut app, "/code/shop");
    press(&mut app, KeyCode::Enter);
    app.asks.clear();

    adds(&mut app, added(How::New, Ok(NookToml::NotNeeded)));

    assert_eq!(shown(&app), "shop");
    assert!(!app.list_has_keys());
}

#[test]
fn what_the_thread_of_a_removed_project_says_late_changes_nothing_even_if_the_project_comes_back() {
    let mut app = managing(Scheme::Plain);
    let old = app.spaces.by_project(&name("docs")).unwrap().number;
    type_keys(&mut app, "\u{10}jjjD");
    assert_eq!(form(&app).label, "docs");
    press(&mut app, KeyCode::Enter);
    app.asks.clear();
    removed(&mut app, "docs");
    assert!(app.spaces.by_number_mut(old).is_none());

    // The project is added again: it is a new space with a number of its own.
    let mut projects = listed(&app, "");
    projects.push((project("docs"), "docs".to_owned()));
    let done = Changed {
        projects,
        added: Some(Added {
            project: name("docs"),
            how: How::Again,
            nook_toml: Ok(NookToml::NotNeeded),
            kind_hints: Vec::new(),
        }),
        ..Changed::default()
    };
    type_keys(&mut app, "\u{10}n");
    app.asks.clear();
    answer(&mut app, Change::Add, Ok(done));
    let new = app.spaces.by_project(&name("docs")).unwrap().number;
    assert_ne!(new, old);

    let late = Response::Snapshot(Snapshot {
        seq: 1,
        tasks: vec![task(9, TaskState::Running, "late", 1)],
    });
    app.daemon(old, Update::Message(late.clone()));
    assert_eq!(
        app.spaces
            .by_project(&name("docs"))
            .unwrap()
            .live
            .tasks()
            .count(),
        0
    );
    app.daemon(old, Update::Lost("late".to_owned()));
    app.daemon(new, Update::Message(late));
    assert_eq!(
        app.spaces
            .by_project(&name("docs"))
            .unwrap()
            .live
            .tasks()
            .count(),
        1
    );
}

#[test]
fn the_keys_that_add_the_repository_are_seen_in_80_columns_after_a_long_name() {
    let mut app = managing(Scheme::Plain);
    app.started_in_unregistered(Path::new(HOME).join("a-long-name-".repeat(20)));

    let screen = text(&render(&mut app, 80, 24));

    assert!(
        screen.contains("is not in nook. ctrl+p and then n adds it."),
        "{screen}"
    );
}

#[test]
fn the_paste_goes_into_the_field_and_narrows_the_rows() {
    let mut app = adding();

    app.paste_into_project_form("billing");

    assert_eq!(rows(&app), ["~/src/billing"]);
    let mut app = about('D');
    app.paste_into_project_form("x");
    assert!(app.project_form.is_some());
}
