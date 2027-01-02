use nook_client::update::{Line, Newer, News, Step, Target, Told};
use nook_protocol::protocol::{Response, Snapshot};
use nook_protocol::task::{Task, TaskState};
use nook_words::{Language, with_language};

use super::*;
use crate::app::Update;
use crate::asker::Want;
use crate::details::Details;
use crate::fixtures::*;
use crate::golden::golden_screens;
use crate::theme::Scheme;
use crate::ui::Does;
use nook_client::ui_settings::KeyAction;

use ratatui::crossterm::event::Event;
use ratatui::layout::Rect;

fn version(text: &str) -> Version {
    text.parse().unwrap()
}

const NOTES: &str = "## The terminal UI updates nook\n\n\
    - A line in the first row says that there is a new version.\n\
    - Agents that stop at a usage limit go on by themselves once the limit is over, also after a \
      restart of the computer.\n\n\
    See [the documentation](https://github.com/yournook/nook/tree/main/docs).";

fn newer(notes: Option<&str>) -> Newer {
    Newer {
        version: version("0.2.0"),
        notes: notes.map(str::to_owned),
    }
}

fn known() -> News {
    News {
        newer: Some(version("0.2.0")),
        ..News::default()
    }
}

fn updated(problem: Option<&str>) -> Told {
    Told::Step(Step::Updated {
        version: version("0.2.0"),
        active_tasks: 1,
        terminals: Vec::new(),
        problem: problem.map(str::to_owned),
    })
}

/// The screen is of nook 0.1.0.
fn with(scheme: Scheme, size: (u16, u16), news: News) -> App {
    let mut app = app(scheme, like_the_design().0);
    *app.new_version = NewVersion {
        dialog: Dialog::new(version("0.1.0"), true),
        ..NewVersion::new(true)
    };
    app.update_told(|dialog| dialog.looked(news));
    render(&mut app, size.0, size.1);
    app
}

fn told(app: &mut App, told: Told) {
    app.update_told(|dialog| dialog.told(told));
}

fn works(app: &mut App) -> Vec<Work> {
    std::mem::take(&mut app.new_version.to_worker)
}

/// The dialog was opened, and the answer is there.
fn offered(scheme: Scheme, size: (u16, u16), notes: Option<&str>, active: Option<u32>) -> App {
    let mut app = with(scheme, size, known());
    press_keys(&mut app, "V");
    told(&mut app, Told::Newer(Ok(Some(newer(notes)))));
    told(&mut app, Told::Active(active));
    app
}

fn updating(scheme: Scheme, size: (u16, u16)) -> App {
    let mut app = offered(scheme, size, None, Some(0));
    press_keys(&mut app, "\n");
    app
}

fn screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let installed = News {
        installed: Some(version("0.2.0")),
        ..News::default()
    };
    let waits = News {
        waits: Some(version("0.2.0")),
        ..News::default()
    };
    let mut part = updating(scheme, size);
    told(&mut part, Told::Step(Step::Checking));
    let mut failed = updating(scheme, size);
    let why = "the checksum of nook-aarch64-apple-darwin.tar.gz is wrong, so nook was not \
               changed. Try again later.";
    told(
        &mut failed,
        Told::Step(Step::Failed {
            why: why.to_owned(),
        }),
    );
    let mut waiting = updating(scheme, size);
    told(&mut waiting, updated(None));
    waiting.go_on_updating();
    let why =
        "the daemon is still the version before, and 1 task(s), lead(s), or terminal(s) are active";
    told(&mut waiting, Told::CanOpen(Err(why.to_owned())));
    waiting.update_told(|dialog| dialog.looked(installed));
    let mut asks = with(scheme, size, installed);
    press_keys(&mut asks, "V");
    let mut newest = with(scheme, size, waits);
    newest.new_version.dialog = Dialog::new(version("0.2.0"), true);
    newest.update_told(|dialog| dialog.looked(waits));
    press_keys(&mut newest, "V");
    told(&mut newest, Told::Newer(Ok(None)));
    let mut build = with(scheme, size, News::default());
    build.new_version.dialog = Dialog::new(version("0.1.0"), false);
    press_keys(&mut build, "V");
    told(&mut build, Told::Newer(Ok(Some(newer(None)))));
    let mut another = updating(scheme, size);
    let later = version("0.2.1");
    told(
        &mut another,
        Told::Step(Step::Downloading {
            version: later,
            of: Target::Nook,
        }),
    );
    let mut older = updating(scheme, size);
    told(&mut older, Told::Older(version("0.0.9")));
    vec![
        ("update-line", with(scheme, size, known())),
        ("update-line-installed", with(scheme, size, installed)),
        ("update-line-waits", with(scheme, size, waits)),
        ("update-offer", offered(scheme, size, Some(NOTES), Some(3))),
        (
            "update-offer-without-notes",
            offered(scheme, size, None, Some(0)),
        ),
        ("update-build-for-developers", build),
        ("update-another-version", another),
        ("update-older", older),
        ("update-runs", part),
        ("update-failed", failed),
        ("update-waiting", waiting),
        ("update-installed", asks),
        ("update-newest", newest),
    ]
}

#[test]
fn every_state_of_an_update_can_be_read_whole_in_every_language() {
    for (language, size) in Language::ALL
        .into_iter()
        .flat_map(|language| [(80, 24), (120, 34)].map(|size| (language, size)))
    {
        with_language(language, || {
            for (name, mut app) in screens(Scheme::Plain, size) {
                let screen = text(&render(&mut app, size.0, size.1));
                let dialog = &app.new_version.dialog;
                let line = dialog.line().map(Line::text);
                let choices = dialog.choices().into_iter().map(Choice::text);
                let choices = choices.filter(|_| dialog.is_open()).map(str::to_owned);
                for wanted in line.into_iter().chain(choices) {
                    let place = format!("{language:?} {size:?} {name}");
                    assert!(screen.contains(&wanted), "{place}: {wanted}\n{screen}");
                }
            }
        });
    }
}

#[test]
fn every_state_of_an_update_looks_like_its_file() {
    golden_screens(screens);
}

fn line_in(app: &mut App, size: (u16, u16)) -> Option<Rect> {
    render(app, size.0, size.1);
    let does = |does: &Does| matches!(does, Does::Action(KeyAction::UpdateNook)).then_some(());
    let places = app.hits.seen(does);
    places.first().map(|&(place, ())| place)
}

#[test]
fn the_line_takes_no_key_and_covers_nothing() {
    for width in 20..=160 {
        let size = (width, 24);
        let mut without = with(Scheme::Dark, size, News::default());
        let mut with_it = with(Scheme::Dark, size, known());
        let before = text(&render(&mut without, width, 24));
        let after = text(&render(&mut with_it, width, 24));
        if line_in(&mut with_it, size).is_some() {
            let line = " nook 0.2.0 is there";
            let gone = after.replacen(line, &" ".repeat(line.len()), 1);
            let same = |text: &str| -> Vec<String> {
                text.lines()
                    .map(|line| line.trim_end().to_owned())
                    .collect()
            };
            assert_eq!(same(&gone), same(&before), "{width}");
        } else {
            assert_eq!(after, before, "{width}");
        }
        for key in ["j", "l", "G", "v", "q"] {
            press_keys(&mut without, key);
            press_keys(&mut with_it, key);
            let [a, b] = [&without, &with_it].map(|app| (app.chosen(), app.closed.is_some()));
            assert_eq!(a, b, "{key}");
        }
        assert!(!with_it.new_version.dialog.is_open());
    }
    assert!(line_in(&mut with(Scheme::Dark, (80, 24), known()), (80, 24)).is_some());
}

#[test]
fn a_click_on_the_line_opens_the_dialog_but_not_while_something_is_typed() {
    let size = (120, 34);
    let mut app = with(Scheme::Dark, size, known());
    let line = line_in(&mut app, size).unwrap();
    press_keys(&mut app, "/login");
    assert_eq!(line_in(&mut app, size), None);
    click(&mut app, (line.x, line.y));
    assert!(!app.new_version.dialog.is_open());
    app.event(Event::Key(KeyCode::Esc.into()));
    press_keys(&mut app, "nA prompt");
    line_in(&mut app, size);
    click(&mut app, (line.x, line.y));
    assert!(app.has_dialog_text() && !app.new_version.dialog.is_open());
    app.form = None;

    line_in(&mut app, size);
    click(&mut app, (line.x, line.y));

    assert!(app.new_version.dialog.is_open());
    assert_eq!(works(&mut app), [Work::Ask]);
}

#[test]
fn a_click_on_the_line_opens_the_dialog_wherever_the_line_is() {
    for size in [(120, 34), (80, 24)] {
        let keys = |keys: &str| {
            let mut app = with(Scheme::Dark, size, known());
            press_keys(&mut app, keys);
            app
        };
        let over_the_board = [
            talking_like_the_design(Scheme::Dark, size),
            lead_like_the_design(Scheme::Dark, size),
        ]
        .map(|mut app| {
            app.new_version = with(Scheme::Dark, size, known()).new_version;
            app
        });
        let open = ["", "\n", "v", "\u{10}"].map(keys);
        assert!(open[1].details.is_some() && open[2].closed.is_some());
        for (number, mut app) in open.into_iter().chain(over_the_board).enumerate() {
            let shown = text(&render(&mut app, size.0, size.1));
            assert!(shown.contains("nook 0.2.0 is there"), "{number}: {shown}");
            let line = line_in(&mut app, size).unwrap();

            click(&mut app, (line.x, line.y));

            assert!(app.new_version.dialog.is_open(), "{number}");
            assert_eq!(works(&mut app), [Work::Ask], "{number}");
        }
    }
}

#[test]
fn the_line_is_not_there_while_a_field_is_open() {
    let size = (120, 34);
    for keys in ["/login", ":new"] {
        let mut app = with(Scheme::Dark, size, known());
        press_keys(&mut app, keys);
        assert!(app.bottom.asks(), "{keys}");

        let shown = text(&render(&mut app, size.0, size.1));

        assert!(!shown.contains("is there"), "{keys}: {shown}");
    }
}

#[test]
fn nothing_but_the_button_updates() {
    let size = (80, 24);
    for keys in ["j", "k", "G", "g", "u", "y", " ", "a", "q", "l"] {
        let mut app = offered(Scheme::Dark, size, Some(NOTES), None);
        works(&mut app);
        press_keys(&mut app, keys);
        assert!(!works(&mut app).contains(&Work::Update), "{keys}");
        assert!(app.talk.is_none() && app.form.is_none(), "{keys}");
    }
    let mut app = offered(Scheme::Dark, size, Some(NOTES), None);
    works(&mut app);
    press_keys(&mut app, "l");
    assert_eq!(works(&mut app), [Work::Hide(version("0.2.0"))]);
    assert!(!app.new_version.dialog.is_open());

    let mut app = offered(Scheme::Dark, size, Some(NOTES), None);
    works(&mut app);
    press_keys(&mut app, "\n");
    assert_eq!(works(&mut app), [Work::Update]);
}

#[test]
fn the_menu_has_the_update_on_the_board_and_in_the_list_of_projects() {
    for first in ["", "\u{10}"] {
        let mut app = with(Scheme::Dark, (120, 34), News::default());
        press_keys(&mut app, first);
        let sections = app.sections();
        let names = { sections.iter() }.flat_map(|section| &section.entries);
        let names: Vec<&str> = names.map(|entry| entry.name.as_str()).collect();
        assert!(names.contains(&"Update nook"), "{names:?}");
        press_keys(&mut app, "V");
        assert_eq!(works(&mut app), [Work::Ask]);
    }
}

#[test]
fn the_page_of_the_release_opens_only_after_a_press() {
    let mut app = offered(Scheme::Dark, (80, 24), Some(NOTES), None);
    assert!(app.asks.is_empty());

    app.event(Event::Key(KeyCode::Char('O').into()));

    let Want::Open(url) = &app.asks[0].want else {
        panic!("{:?}", app.asks);
    };
    assert_eq!(url, "https://github.com/yournook/nook/releases/tag/v0.2.0");
}

/// Lets the time pass in which nobody types.
fn rest(app: &mut App) {
    app.clock = now() + REST;
    app.go_on_updating();
}

/// The update has ended, and the new program could open.
fn ready(app: &mut App) {
    told(app, updated(None));
    rest(app);
    told(app, Told::CanOpen(Ok(version("0.2.0"))));
    rest(app);
}

#[test]
fn the_screen_starts_again_by_itself_where_the_person_was() {
    let mut app = updating(Scheme::Dark, (120, 34));
    ready(&mut app);

    assert!(app.leave);
    let chosen = app.chosen().unwrap();
    let at = app.starts_again_at().unwrap();
    assert_eq!(at, format!("project=app task={chosen}"));
}

#[test]
fn what_was_typed_keeps_the_screen_open() {
    let size = (120, 34);
    let closed = || {
        let mut app = updating(Scheme::Dark, size);
        press_keys(&mut app, "q");
        app
    };
    for (typed, gone) in [
        ("nA new task", "a form"),
        ("/login", "a search"),
        (":new", "a command"),
        (" ", "the menu"),
        ("?", "the help"),
    ] {
        let mut app = closed();
        press_keys(&mut app, typed);
        ready(&mut app);
        assert!(!app.leave, "{gone}");
        // It was typed between the answer of the new program and the start.
        let mut app = closed();
        told(&mut app, updated(None));
        rest(&mut app);
        told(&mut app, Told::CanOpen(Ok(version("0.2.0"))));
        press_keys(&mut app, typed);
        app.clock = now() + 2 * REST;
        app.go_on_updating();
        assert!(!app.leave, "{gone}");
    }
    for mut app in [
        talking_like_the_design(Scheme::Dark, size),
        lead_like_the_design(Scheme::Dark, size),
    ] {
        app.new_version = closed().new_version;
        ready(&mut app);
        assert!(!app.leave, "a conversation");
    }

    let mut app = closed();
    told(&mut app, updated(None));
    told(&mut app, Told::CanOpen(Ok(version("0.2.0"))));
    app.clock = now();
    press_keys(&mut app, "j");
    app.go_on_updating();
    assert_eq!(
        works(&mut app).last(),
        Some(&Work::Update),
        "a key just now"
    );
    ready(&mut app);
    assert!(app.leave);
}

#[test]
fn a_person_who_leaves_during_an_update_starts_nothing() {
    let mut app = updating(Scheme::Dark, (120, 34));
    press_keys(&mut app, "qqq");
    assert!(app.leave);
    assert_eq!(app.starts_again_at(), None);
}

fn begun_at(text: &str, tasks: Vec<Task>) -> App {
    let mut app = blank_app(Scheme::Dark);
    app.begin_at(MachineId::FIRST, &OpenAt::read(text));
    from_daemon(
        &mut app,
        Update::Message(Response::Snapshot(Snapshot { seq: 1, tasks })),
    );
    app
}

#[test]
fn the_new_program_opens_the_same_task_and_its_details() {
    let tasks = || {
        vec![
            task(1, TaskState::Passed, "all checks passed", 60),
            task(2, TaskState::Passed, "all checks passed", 50),
            task(3, TaskState::Cleaned, "removed the worktree", 40),
        ]
    };
    let id = |task: &Option<Details>| task.as_ref().map(|open| open.task.get());
    for (text, chosen, details) in [
        ("project=app task=1", 1, None),
        ("project=app task=2", 2, None),
        ("project=app task=1 details=1", 1, Some(1)),
        ("project=app task=1 details=3", 1, Some(3)),
        ("project=app task=1 details=9", 1, None),
        ("later=word project=app task=1 words", 1, None),
    ] {
        let app = begun_at(text, tasks());
        let selected = app.spaces.selected().unwrap().task.get();
        assert_eq!((selected, id(&app.details)), (chosen, details), "{text}");
    }
    for text in [
        "",
        "project=other details=1",
        "project=no/name",
        "details=1",
    ] {
        assert!(begun_at(text, tasks()).details.is_none(), "{text}");
    }
}

#[test]
fn what_one_screen_writes_the_next_one_reads() {
    let mut app = with(Scheme::Dark, (120, 34), known());
    press_keys(&mut app, "\n");
    let task = app.details.as_ref().unwrap().task;

    let at = OpenAt::read(&app.open_at());

    let last = at.last(None).unwrap();
    assert_eq!((last.project.to_string(), last.group), ("app".into(), None));
    assert_eq!((at.task, at.details), (Some(task), Some(task)));
    let of_group = OpenAt::read("project=app group=g task=1");
    assert_eq!(of_group.last(None).unwrap().group, "g".parse().ok());
}
