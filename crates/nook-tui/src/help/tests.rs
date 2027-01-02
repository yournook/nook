use std::collections::BTreeSet;

use nook_protocol::task::{TaskId, TaskState};
use nook_words::{Language, say, with_language};

use super::{Meaning, Topic};
use crate::app::{App, Bottom};
use crate::canvas::{THICK, THIN};
use crate::fixtures::answers::Asked;
use crate::fixtures::*;
use crate::keys::fill;
use crate::menu::tests::{Made, screens};
use crate::motion::TURN;
use crate::parts::{columns, control};
use crate::terminal::Keyboard;
use crate::theme::Scheme;
use crate::ui::Does;
use nook_client::ui_settings::Keys;

use ratatui::crossterm::event::{Event, KeyCode, MouseEventKind};
use ratatui::layout::Rect;

const SIZES: [(u16, u16); 2] = [(120, 34), (80, 24)];

fn middle(area: Rect) -> (u16, u16) {
    (area.x + area.width / 2, area.y)
}

fn with_keys(mut app: App, size: (u16, u16), keys: &str) -> App {
    render(&mut app, size.0, size.1);
    press_keys(&mut app, keys);
    render(&mut app, size.0, size.1);
    app
}

fn talking(size: (u16, u16)) -> App {
    let mut app = talking_like_the_design(Scheme::Plain, size);
    app.event(Event::Key(control('g')));
    app
}

type Kind = (&'static str, Topic, Box<dyn Fn() -> App>);

fn kinds(size: (u16, u16)) -> Vec<Kind> {
    let board = || {
        let states = [
            TaskState::NeedsReview,
            TaskState::Running,
            TaskState::Dropped,
        ];
        let tasks = states.into_iter().zip(1..);
        let tasks = tasks.map(|(state, id)| task(id, state, "why", 1));
        app(Scheme::Plain, tasks.collect())
    };
    let board = move |keys| move || with_keys(board(), size, keys);
    vec![
        ("board", Topic::Columns, Box::new(board(""))),
        (
            "no task",
            Topic::Columns,
            Box::new(move || with_keys(app(Scheme::Plain, vec![]), size, "")),
        ),
        ("details", Topic::Decisions, Box::new(board("\n"))),
        ("closed", Topic::Decisions, Box::new(board("v"))),
        ("closed details", Topic::Decisions, Box::new(board("v\n"))),
        (
            "projects",
            Topic::Projects,
            Box::new(move || with_keys(managing(Scheme::Plain), size, "\u{10}")),
        ),
        (
            "no project",
            Topic::Projects,
            Box::new(move || with_keys(no_project(Scheme::Plain), size, "")),
        ),
        (
            "conversation",
            Topic::Talking,
            Box::new(move || talking(size)),
        ),
    ]
}

#[test]
fn it_opens_at_the_topic_of_the_screen_and_each_way_out_leaves_the_screen_as_it_was() {
    for size in SIZES {
        for (name, topic, make) in kinds(size) {
            for way in ["esc", "q", "?", "cross", "outside"] {
                let mut app = make();
                let before = render(&mut app, size.0, size.1);

                press(&mut app, KeyCode::Char('?'));
                let shown = text(&render(&mut app, size.0, size.1));
                assert_eq!(app.help, Some(topic), "{name}");
                assert!(shown.contains("─ Help ─"), "{name}: {shown}");
                let (frame, cross) = app.hits.window();
                match way {
                    "esc" => press(&mut app, KeyCode::Esc),
                    "cross" => click(&mut app, middle(cross)),
                    "outside" => click(&mut app, (frame.x - 1, frame.y)),
                    key => press_keys(&mut app, key),
                }

                assert_eq!(app.help, None, "{name}: {way}");
                app.pointer = None;
                let after = render(&mut app, size.0, size.1);
                assert_eq!(after, before, "{name}: {way}");
                assert_eq!(app.bottom, Bottom::Keys, "{name}: {way}");
            }
        }
    }
}

#[test]
fn a_click_on_its_button_opens_it_on_every_screen_also_while_the_user_types_to_the_agent() {
    for size in SIZES {
        let typing = move || talking_like_the_design(Scheme::Plain, size);
        let mut all = kinds(size);
        all.push(("typing", Topic::Talking, Box::new(typing)));
        for (name, topic, make) in all {
            let mut app = make();
            let before = render(&mut app, size.0, size.1);
            let button = app.hits.button(KeyCode::Char('?'));
            let button = button.unwrap_or_else(|| panic!("{name} {size:?}"));
            click(&mut app, middle(button));
            assert_eq!(app.help, Some(topic), "{name}");

            // Nothing that is typed or pasted reaches the agent.
            app.to_session.clear();
            press(&mut app, KeyCode::Char('x'));
            app.event(Event::Paste("text".to_owned()));
            assert!(app.to_session.is_empty(), "{name}");

            press(&mut app, KeyCode::Esc);
            app.pointer = None;
            assert_eq!(render(&mut app, size.0, size.1), before, "{name}");
        }
    }
}

#[test]
fn in_a_field_the_button_is_not_there_and_its_key_is_a_letter() {
    let mut app = with_keys(app(Scheme::Plain, vec![]), (120, 34), "/what?");

    assert_eq!(app.help, None);
    assert!(matches!(&app.bottom, Bottom::Find(field) if field.text() == "what?"));
    assert_eq!(app.hits.button(KeyCode::Char('?')), None);
    press(&mut app, KeyCode::Esc);
    press_keys(&mut app, ":help\n");
    assert_eq!(app.help, Some(Topic::Columns));
}

#[test]
fn every_topic_is_reached_by_keys_by_the_wheel_and_by_a_click() {
    let size = (80, 24);
    let mut app = with_keys(app(Scheme::Plain, vec![]), size, "?");
    for next in [
        KeyCode::Char('j'),
        KeyCode::Down,
        KeyCode::Tab,
        KeyCode::Char('ｊ'),
    ] {
        for topic in Topic::ALL {
            assert_eq!(app.help, Some(topic), "{next:?}");
            press(&mut app, next);
        }
        assert_eq!(app.help, Some(Topic::Columns), "it goes round");
    }
    for before in [KeyCode::Char('k'), KeyCode::Up, KeyCode::BackTab] {
        press(&mut app, before);
        assert_eq!(app.help, Some(Topic::Keys), "{before:?}");
        press(&mut app, KeyCode::Down);
    }
    render(&mut app, size.0, size.1);
    mouse(&mut app, MouseEventKind::ScrollDown, (40, 12));
    assert_eq!(app.help, Some(Topic::Projects));
    mouse(&mut app, MouseEventKind::ScrollUp, (40, 12));
    assert_eq!(app.help, Some(Topic::Columns));
    for topic in Topic::ALL {
        let row = app.hits.place(&Does::Topic(topic)).unwrap();
        click(&mut app, (row.x, row.y));
        assert_eq!(app.help, Some(topic));
    }
}

#[test]
fn no_key_reaches_the_screen_behind_it() {
    let size = (120, 34);
    for (name, _, make) in kinds(size) {
        let mut app = make();
        let before = render(&mut app, size.0, size.1);
        app.asks.clear();
        press(&mut app, KeyCode::Char('?'));
        for key in (' '..='~').filter(|key| !matches!(key, '?' | 'q')) {
            press(&mut app, KeyCode::Char(key));
        }
        assert!(app.help.is_some() && app.asks.is_empty(), "{name}");
        press(&mut app, KeyCode::Esc);
        assert_eq!(render(&mut app, size.0, size.1), before, "{name}");
    }
}

#[test]
fn nothing_that_it_says_is_cut_off() {
    let mut cut = Vec::new();
    let keyboards = [Keyboard::Exact, Keyboard::Plain];
    for (language, size, keyboard) in Language::ALL.into_iter().flat_map(|language| {
        let all = SIZES.into_iter();
        all.flat_map(move |size| keyboards.map(|it| (language, size, it)))
    }) {
        for topic in Topic::ALL {
            let mut app = app(Scheme::Plain, vec![]);
            app.keyboard = keyboard;
            app.help = Some(topic);
            let (screen, groups, larger) = with_language(language, || {
                let screen = text(&render(&mut app, size.0, size.1));
                (screen, topic.groups(), say!("A larger window shows more"))
            });
            // Japanese breaks a line also where no space is.
            let whole = |said: &str| said.split_whitespace().collect::<String>();
            let rows = screen.lines().filter_map(|line| line.split('│').nth(2));
            let said = whole(&rows.collect::<String>());
            let keys = app.settings.keys();
            let holds = |it: &Meaning| it.holds_for(keyboard, keys);
            let all = groups.into_iter().flatten().filter(holds);
            for Meaning { term, text, .. } in all {
                let wanted = whole(&fill(keys, &format!("{term} {text}")));
                if !said.contains(&wanted) {
                    cut.push(format!("{language:?} {size:?} {topic:?}: {wanted}"));
                }
            }
            assert!(said.contains(&topic.url()), "{size:?}: {screen}");
            if screen.contains(larger) {
                cut.push(format!("{language:?} {size:?}: {screen}"));
            }
        }
    }
    assert!(cut.is_empty(), "{}", cut.join("\n"));
    let mut app = app(Scheme::Plain, vec![]);
    app.help = Some(Topic::Keys);
    let screen = text(&render(&mut app, 80, 18));
    assert!(screen.contains("A larger window shows more"), "{screen}");
    for (width, height) in [(1, 1), (5, 3), (30, 8), (40, 24)] {
        render(&mut app, width, height);
    }
}

/// A word as wide as the place of the words would else touch its text, or have a row of its own.
#[test]
fn a_word_and_what_it_means_are_apart_and_in_the_same_row_in_every_language() {
    for (language, topic) in Language::ALL
        .into_iter()
        .flat_map(|language| Topic::ALL.map(|topic| (language, topic)))
    {
        let mut app = app(Scheme::Plain, vec![]);
        app.help = Some(topic);
        let (screen, groups) = with_language(language, || {
            (text(&render(&mut app, 120, 34)), topic.groups())
        });
        let rows = screen.lines().filter_map(|line| line.split('│').nth(2));
        let rows: Vec<_> = rows.map(str::trim).collect();
        let keys = app.settings.keys();
        let words = { groups.iter().flatten() }.filter(|it| {
            !it.term.contains('<') && it.holds_for(app.keyboard, keys) && columns(it.term) <= 12
        });
        for Meaning { term, .. } in words {
            let is_beside = |row: &&str| {
                let text = row.strip_prefix(term);
                text.is_some_and(|text| text.starts_with(' ') && !text.trim().is_empty())
            };
            let place = format!("{language:?} {topic:?} {term}");
            assert!(rows.iter().any(is_beside), "{place}: {screen}");
        }
    }
}

fn terms(topics: &[Topic], keyboard: Keyboard) -> BTreeSet<String> {
    let keys = Keys::default();
    let groups = topics.iter().flat_map(|topic| topic.groups());
    let meanings = groups.flatten();
    let meanings = meanings.filter(|it| it.holds_for(keyboard, &keys));
    let terms: Vec<_> = meanings.map(|it| fill(&keys, it.term)).collect();
    let words = terms.iter().flat_map(|it| it.split(' '));
    words.map(str::to_owned).collect()
}

fn every_screen(size: (u16, u16)) -> Vec<Made> {
    let mut all = screens(size);
    all.push((
        "closed tasks".to_owned(),
        Box::new(move || {
            let app = app(Scheme::Plain, like_the_design_with_pull_requests());
            with_keys(app, size, "v")
        }),
    ));
    all.push((
        "pull requests".to_owned(),
        Box::new(move || {
            let app = app(Scheme::Plain, like_the_design_with_pull_requests());
            with_keys(app, size, "")
        }),
    ));
    all.push((
        "reasons".to_owned(),
        Box::new(move || {
            let (overview, results) = several_signals();
            let mut app = with_keys(app(Scheme::Plain, vec![overview]), size, "");
            open(&mut app, results, &named);
            with_keys(app, size, "j")
        }),
    ));
    for keys in ["", "\u{10}"] {
        all.push((
            format!("projects {keys}"),
            Box::new(move || with_keys(managing(Scheme::Plain), size, keys)),
        ));
    }
    all.push((
        "no project".to_owned(),
        Box::new(move || with_keys(no_project(Scheme::Plain), size, "")),
    ));
    all
}

#[test]
fn every_key_of_the_list_of_keys_is_explained() {
    for size in SIZES {
        for (name, make) in every_screen(size) {
            let mut app = make();
            for keyboard in [Keyboard::Exact, Keyboard::Plain] {
                app.keyboard = keyboard;
                // The keys of the list of projects mean something else there.
                let explained = if app.list_has_keys() {
                    terms(&[Topic::Projects, Topic::Groups, Topic::Keys], keyboard)
                } else {
                    terms(&Topic::ALL, keyboard)
                };
                for entry in app.sections().iter().flat_map(|it| &it.entries) {
                    // Its second key is for what the first one is explained with.
                    let label = entry.label.strip_suffix(" ctrl+f");
                    for key in label.unwrap_or(&entry.label).split(' ') {
                        assert!(explained.contains(key), "{name}: {} ({key})", entry.label);
                    }
                }
            }
        }
    }
}

#[test]
fn every_mark_that_is_drawn_is_explained() {
    let explained = terms(&Topic::ALL, Keyboard::Plain)
        .into_iter()
        .collect::<String>();
    let borders: String = [&THIN, &THICK]
        .map(|it| {
            [
                it.top_left,
                it.top_right,
                it.bottom_left,
                it.bottom_right,
                it.horizontal,
                it.vertical,
            ]
            .concat()
        })
        .concat();
    let mut marks = BTreeSet::new();
    for size in SIZES {
        for (_, make) in every_screen(size) {
            let screen = text(&render(&mut make(), size.0, size.1));
            marks.extend(screen.chars().filter(|char| !char.is_ascii()));
            // A mark of ASCII is alone, or before a step or a number.
            for word in screen.split(|char: char| char.is_whitespace() || borders.contains(char)) {
                let name = word.trim_start_matches(['?', '!', '-']);
                if name.is_empty()
                    || ["agent", "gates", "you", "PR"].contains(&name)
                    || name.parse::<u64>().is_ok()
                {
                    marks.extend(word.strip_suffix(name).unwrap().chars());
                }
            }
        }
    }
    marks.retain(|&mark| !borders.contains(mark) && !mark.is_alphanumeric());

    // The help shows one of the marks that a running one goes through.
    let turning: String = TURN.concat();
    let turned = |mark| if turning.contains(mark) { '⠹' } else { mark };
    let marks: BTreeSet<char> = marks.into_iter().map(turned).collect();

    for mark in "·▸⠹?✓✗!-●○▌↓…✕".chars() {
        assert!(marks.contains(&mark), "{mark} was not drawn: {marks:?}");
    }
    for mark in marks {
        assert!(explained.contains(mark), "{mark} is not explained");
    }
}

/// As GitHub links to the headings. One that is a link has no text below it, because its section
/// has moved to another page.
fn anchors(page: &str) -> Vec<String> {
    let headings = page.lines().filter(|line| line.starts_with("##"));
    let headings = headings.filter(|line| !line.contains('['));
    let anchor = |line: &str| {
        let title = line.trim_start_matches('#').trim().to_lowercase();
        let title = title.replace(' ', "-");
        title
            .chars()
            .filter(|char| char.is_alphanumeric() || *char == '-')
            .collect()
    };
    headings.map(anchor).collect()
}

#[test]
fn every_topic_opens_a_page_that_exists_at_a_heading_that_has_text() {
    let size = (80, 24);
    for topic in Topic::ALL {
        let url = topic.url();
        let docs = "https://github.com/yournook/nook/blob/main/docs/";
        let address = url.strip_prefix(docs).unwrap_or_else(|| panic!("{url}"));
        let (file, anchor) = match address.split_once('#') {
            Some((file, anchor)) => (file, Some(anchor)),
            None => (address, None),
        };
        let path = format!("{}/../../docs/{file}", env!("CARGO_MANIFEST_DIR"));
        let page = std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{url}: {err}"));
        if let Some(anchor) = anchor {
            let anchors = anchors(&page);
            assert!(anchors.iter().any(|it| it == anchor), "{url}: {anchors:?}");
        }

        for way in ["enter", "link", "button"] {
            let mut app = app(Scheme::Plain, vec![]);
            app.help = Some(topic);
            render(&mut app, size.0, size.1);
            let (link, button) = (
                app.hits.place(&Does::Page).unwrap(),
                app.hits.buttons()[0].0,
            );
            match way {
                "enter" => press(&mut app, KeyCode::Enter),
                "link" => click(&mut app, (link.x, link.bottom() - 1)),
                _ => click(&mut app, middle(button)),
            }
            let Some((_, Asked::Open(asked))) = app.asks.pop().map(answers::asked) else {
                panic!("{way} opens nothing");
            };
            assert_eq!(asked, url, "{way}");
            assert_eq!(app.help, Some(topic), "{way}: the help stays open");
        }
    }
}

#[test]
fn it_says_at_once_when_no_browser_could_be_opened_and_hides_nothing_for_it() {
    let size = (80, 24);
    let mut app = with_keys(app(Scheme::Plain, vec![]), size, "?\n");
    let result = Err("No browser could be opened.".to_owned());
    app.answered(answers::tried(result));

    let screen = text(&render(&mut app, size.0, size.1));
    assert!(screen.contains("No browser could be opened."), "{screen}");
    assert!(screen.contains("enter Read more"), "{screen}");
    assert!(screen.contains('╰'), "the frame is whole: {screen}");
}

#[test]
fn a_task_that_changes_behind_it_does_not_close_it() {
    let mut app = with_keys(
        app(Scheme::Plain, vec![task(1, TaskState::Running, "why", 1)]),
        (120, 34),
        "?j",
    );
    put(&mut app, task(1, TaskState::Failed, "why", 1));
    assert_eq!(app.help, Some(Topic::Projects));
    assert_eq!(app.spaces.shown().selected, TaskId::new(1));
}
