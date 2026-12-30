use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use nook_core::conflicts::{Conflict, FoundConflicts, LookedTask};
use nook_core::protocol::Response;
use nook_core::task::{Task, TaskState};
use nook_core::ui_settings::{InUse, Look, Setting};
use ratatui::crossterm::event::{Event, MediaKeyCode};
use ratatui::layout::Position;

use super::{command, label, name, named, pair, *};
use crate::app::Update;
use crate::fixtures::*;
use crate::help::Topic;
use crate::menu::tests::screens;
use crate::parts::{columns, control};
use crate::session::What;
use crate::talk_to::TalkTo;
use crate::terminal::Keyboard;
use crate::theme::Scheme;
use crate::ui::Does;

mod second_key;

const SIZE: (u16, u16) = (120, 34);
/// Wide enough that no button is left out.
const LARGE: (u16, u16) = (300, 50);

/// The settings of a file with these lines about all windows, and maybe tables after them. None of
/// them is wrong.
fn with_lines(lines: &str) -> InUse {
    let file = Look::Text(format!("[keys.board]\n{lines}\n"));
    let (settings, wrong) = InUse::begin(&file, Ok(BTreeMap::new()));
    assert_eq!(wrong, [""; 0], "{lines}");
    settings
}

/// Lets the file say `lines` about the keys of all windows, or what a table of `lines` is for,
/// without a word about it.
fn set(app: &mut App, lines: &str) {
    // A table can be there only once.
    let own = lines.strip_prefix("[keys.board]\n");
    *app.settings = with_lines(own.unwrap_or(lines));
}

fn keys(lines: &str) -> Keys {
    with_lines(lines).keys().clone()
}

/// What a person has after they saved the file with this text.
fn save(app: &mut App, text: &str) {
    app.settings_changed(&Look::Text(text.to_owned()), Ok(BTreeMap::new()));
}

/// Each action has a key that is not the default one of any.
fn all_other() -> String {
    let alt = ('a'..='z')
        .chain('0'..='9')
        .map(|char| format!("alt+{char}"));
    let others = alt.chain((1..=12).map(|number| format!("f{number}")));
    let others = others.chain("!#$%&()*+,-;=@[]^_{|}~".chars().map(String::from));
    let all = KeyAction::ALL.iter().zip(others);
    let lines: Vec<_> = all
        .map(|(action, key)| format!("{} = \"{key}\"", action.verb()))
        .collect();
    assert_eq!(lines.len(), KeyAction::ALL.len());
    lines.join("\n")
}

/// Every line that takes the keys of an action away.
fn none() -> String {
    let lines = KeyAction::ALL.iter();
    let lines: Vec<_> = lines.map(|it| format!("{} = []", it.verb())).collect();
    lines.join("\n")
}

/// Every screen that has keys of the board, in the states in which they do something.
fn everywhere() -> Vec<(String, App)> {
    let made = screens(SIZE).into_iter();
    let made = made.filter(|(name, _)| !name.ends_with(" l") || name == "details failed l");
    let mut all: Vec<_> = made.map(|(name, make)| (name, make())).collect();
    // In the middle of something long, so that each movement shows.
    let text = all.iter().find(|(name, _)| name == "details failed l");
    let mut text = text.unwrap().1.clone();
    type_keys(&mut text, "gg");
    all.push(("the start of a text".to_owned(), text));
    let long: Vec<_> = (0..200).map(|line| format!("line {line}\r\n")).collect();
    let long = long.concat();
    let mut talk = beside(Window::Talk);
    print(&mut talk, &long);
    // From the changes to the terminal.
    type_keys(&mut talk, "d");
    press(&mut talk, control('u'));
    all.push(("a long conversation".to_owned(), talk.clone()));
    tell(&mut talk, What::Message(Response::SessionEnded));
    put(&mut talk, task(1, TaskState::Failed, "why", 1));
    all.push(("a long conversation that ended".to_owned(), talk));
    let mut lead = beside(Window::Lead);
    print_lead(&mut lead, &long);
    press(&mut lead, control('u'));
    all.push(("a long one with a lead".to_owned(), lead));
    let mut closed = app(Scheme::Plain, like_the_design_with_pull_requests());
    render(&mut closed, SIZE.0, SIZE.1);
    type_keys(&mut closed, "v");
    all.push(("the closed tasks".to_owned(), closed.clone()));
    type_keys(&mut closed, "/a\n");
    all.push(("a search in the closed tasks".to_owned(), closed));
    let mut projects = managing(Scheme::Plain);
    render(&mut projects, SIZE.0, SIZE.1);
    all.push(("the first project".to_owned(), projects.clone()));
    press(&mut projects, control('j'));
    all.push(("the second project".to_owned(), projects.clone()));
    press(&mut projects, control('p'));
    all.push(("the list of projects".to_owned(), projects));
    let mut group = shop_board(Scheme::Plain, SIZE);
    all.push(("the board of a group".to_owned(), group.clone()));
    press(&mut group, control('p'));
    all.push(("a group in the list".to_owned(), group));
    let mut lists = retry_stop_screens(Scheme::Plain, SIZE).into_iter();
    let (name, stopped) = lists.find(|it| it.0 == "retries-stopped-list").unwrap();
    all.push((name.to_owned(), stopped));
    // What only such a task has.
    for (name, overview) in [
        ("a note", with_a_note().0),
        ("a task that is stuck", stuck(9, (6, TaskState::Dropped))),
        ("a pull request", ready_pull_requests().remove(0)),
        ("another earlier task", behind()),
    ] {
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, SIZE.0, SIZE.1);
        app.settle_details();
        all.push((name.to_owned(), app.clone()));
        press(&mut app, KeyCode::Enter);
        all.push((format!("the details of {name}"), app));
    }
    all
}

/// The board with a task that a person decides about.
fn board() -> App {
    let tasks = [(1, TaskState::NeedsReview), (2, TaskState::NeedsReview)];
    let tasks = tasks.map(|(id, state)| task(id, state, "why", 60));
    let mut app = app(Scheme::Plain, tasks.into());
    render(&mut app, SIZE.0, SIZE.1);
    app.settle_details();
    let overview = app.spaces.shown().selected_task().unwrap().clone();
    give_results(&mut app, results(&overview));
    app
}

/// The screen as it is with the default keys, and what else a key can change.
fn seen(app: &App) -> String {
    let mut app = app.clone();
    set(&mut app, "");
    // The row that waits for a second key names the first one, which is another one then.
    let waits = matches!(app.bottom, Bottom::Waits(_));
    if waits {
        app.bottom = Bottom::Keys;
    }
    let screen = screen(&mut app, SIZE);
    let pane = app.details.as_ref().map(|details| details.pane);
    let (chosen, asks) = (app.spaces.shown().selected, app.asks.len());
    format!("{screen}\n{chosen:?} {pane:?} {asks} {waits} {}", app.leave)
}

/// Presses the first default of `action`, which can be two keys.
fn press_default(app: &mut App, action: KeyAction) {
    for event in events_of(Keys::default().of(action)[0]) {
        press(app, event);
    }
}

/// `docs/terminal-ui/keys.md#where-they-count`
#[test]
fn every_action_works_with_another_key_and_without_one_from_the_list_on_every_screen() {
    // Each kind of screen has a thread of its own.
    let mut kinds: BTreeMap<String, Vec<(String, App)>> = BTreeMap::new();
    for (name, app) in everywhere() {
        let kind = format!("{:?}", app.screen().unwrap());
        kinds.entry(kind).or_default().push((name, app));
    }
    assert_eq!(kinds.len(), 7, "{:?}", kinds.keys());
    let look = |all: Vec<(String, App)>| {
        let (mut works, mut listed) = (BTreeSet::new(), BTreeSet::new());
        for (name, app) in all {
            let before = seen(&app);
            let here = app.screen().unwrap();
            for &action in KeyAction::ALL.iter().filter(|it| it.works(here)) {
                let told = format!("{name}: {}", action.verb());
                if TalkTo::has(Some(&app.who_is_there()), action) == Some(false) {
                    // Only a single key says that nobody is there. The row after `talk` shows it.
                    continue;
                }
                // Each window has it from its own table.
                let line = |app: &mut App, keys: &str| {
                    let (window, verb) = (here.window().name(), action.verb());
                    set(app, &format!("[keys.{window}]\n{verb} = {keys}"));
                };
                let does = app.action_of(default_of(action));
                let is_two = Keys::default().of(action)[0].then.is_some();
                if does != Some(action) && !is_two {
                    // The two that share a key, of which only one counts.
                    let both = [Some(KeyAction::New), Some(KeyAction::NextMatch)];
                    assert!(
                        both.contains(&does) && both.contains(&Some(action)),
                        "{told}"
                    );
                    continue;
                }
                let mut changed = app.clone();
                line(&mut changed, "\"f12\"");
                for &keys in Keys::default().of(action) {
                    let first = events_of(keys)[0];
                    assert_ne!(changed.action_of(first), Some(action), "{told}");
                    let after = keys
                        .then
                        .map_or(vec![], |_| changed.after(here, keys.first));
                    assert!(after.iter().all(|(_, it)| *it != action), "{told}");
                }
                let f12 = KeyCode::F(12);
                assert_eq!(changed.action_of(f12.into()), Some(action), "{told}");
                let mut without = app.clone();
                line(&mut without, "[]");
                let entries = without.sections().into_iter().flat_map(|it| it.entries);
                let mut entries = entries.filter(|it| it.key == Some(Press::Do(action)));
                let entry = entries.next();
                // To draw takes time: what it does was compared on a screen of this kind already.
                let pair = format!("{here:?} {}", action.verb());
                let is_known = entry.is_none() || listed.contains(&pair);
                if works.contains(&pair) && is_known {
                    continue;
                }

                let mut by_default = app.clone();
                press_default(&mut by_default, action);
                let expected = seen(&by_default);
                if expected != before {
                    works.insert(pair.clone());
                }
                press(&mut changed, f12);
                assert_eq!(seen(&changed), expected, "{told}");
                // The same with two keys, of which the first one does nothing yet.
                if (here, action) != (Screen::Board, KeyAction::Talk) {
                    let mut two = app.clone();
                    line(&mut two, "\"f11 f12\"");
                    press(&mut two, KeyCode::F(11));
                    assert!(matches!(two.bottom, Bottom::Waits(_)), "{told}");
                    press(&mut two, f12);
                    assert_eq!(seen(&two), expected, "{told}: two keys");
                }

                if let Some(entry) = entry {
                    assert_eq!(entry.label, "", "{told}");
                    assert!(entries.next().is_none(), "{told}");
                    listed.insert(pair);
                    without.menu = Some(Press::Do(action));
                    press(&mut without, KeyCode::Enter);
                    assert_eq!(seen(&without), expected, "{told}");
                }
            }
        }
        (works, listed)
    };
    let (mut works, mut listed) = (BTreeSet::new(), BTreeSet::new());
    std::thread::scope(|scope| {
        let parts = kinds.into_values().map(|all| scope.spawn(|| look(all)));
        let parts: Vec<_> = parts.collect();
        for part in parts {
            let (more, also) = part.join().unwrap();
            works.extend(more);
            listed.extend(also);
        }
    });
    assert_eq!(
        missing_in(&works),
        [""; 0],
        "no screen shows that these work"
    );
    has_all_but_what_another_entry_does(&listed);
}

/// Each screen with each of its actions that is not in `found`.
fn missing_in(found: &BTreeSet<String>) -> Vec<String> {
    let screens = [
        Screen::Board,
        Screen::Details,
        Screen::Closed,
        Screen::Talk,
        Screen::Ended,
        Screen::Lead,
        Screen::Projects,
    ];
    let all = screens.into_iter().flat_map(|on| {
        let here = KeyAction::ALL.iter().filter(move |it| it.works(on));
        here.map(move |it| format!("{on:?} {}", it.verb()))
    });
    all.filter(|it| !found.contains(it)).collect()
}

/// `listed` is what the lists of keys have of each screen for actions without a key.
fn has_all_but_what_another_entry_does(listed: &BTreeSet<String>) {
    // Which of these a task offers is up to its state, so one window has to show each.
    let is_of_task = |verb: &str| {
        let action = KeyAction::named(verb).unwrap();
        let screens = [Screen::Board, Screen::Ended];
        screens.iter().all(|on| action.works(*on)) && !action.works(Screen::Lead)
    };
    let (of_task, others): (Vec<_>, Vec<_>) = missing_in(listed)
        .into_iter()
        .partition(|it| is_of_task(it.split_once(' ').unwrap().1));
    for pair in of_task {
        let verb = pair.split_once(' ').unwrap().1;
        assert!(listed.iter().any(|it| it.ends_with(&format!(" {verb}"))));
    }
    // The list itself is not in the list. To leave is another entry then, which has a key. The
    // rest does the same as an entry that is there: `back`, `talk`, or `open`. None of the closed
    // tasks here has a conversation.
    let expected = [
        "Board menu",
        "Board leave",
        "Details menu",
        "Closed menu",
        "Closed closed",
        "Closed talk",
        "Talk menu",
        "Talk open",
        "Ended menu",
        "Lead menu",
        "Lead open",
        "Projects menu",
        "Projects leave",
        "Projects left",
        "Projects right",
        "Projects projects",
    ];
    assert_eq!(others, expected);
}

/// The keys that a text names, if they are not words too.
fn names_a_key(word: &str) -> bool {
    static NAMES: LazyLock<BTreeSet<String>> = LazyLock::new(|| {
        let keys = Keys::default();
        let all = KeyAction::ALL.iter().flat_map(|it| keys.of(*it));
        all.map(ToString::to_string).collect()
    });
    // `a` is mostly the article, and `?` stands before something that waits for an answer.
    let is_word = ["a", "?"].contains(&word) || word.len() > 1 && !word.contains('+');
    !is_word && NAMES.contains(word)
}

#[test]
fn no_screen_and_no_list_names_a_default_key_that_was_changed() {
    let all_other = all_other();
    for (name, mut app) in everywhere() {
        set(&mut app, &all_other);
        let here = app.screen().unwrap();
        let is_own = |key: KeyEvent| {
            let Some(key) = named(key) else {
                return key.code == KeyCode::Esc;
            };
            // They always do the same.
            ["ctrl+c", "ctrl+g"].contains(&&*key.to_string())
        };
        for opened in [false, true] {
            if opened {
                app.open_menu();
            }
            let shown = screen(&mut app, SIZE);
            for (_, does) in &app.hits.places {
                if let Does::Key(key) | Does::Entry(Press::Key(key)) = does {
                    assert!(is_own(*key), "{name}: {key:?}\n{shown}");
                }
            }
            // What stands at a line without a space is the rest of a word behind a window.
            // Here "A" is a word, and everywhere else it is a key.
            let shown = shown.replace("A dropped task", "");
            let shown = shown.replace("A retry can hang", "");
            let words = shown
                .split(|char: char| char.is_whitespace() || matches!(char, ',' | '.' | '/' | ':'));
            // The lead says "I" of itself.
            let words = words.filter(|word| *word != "I" || here != Screen::Lead);
            // The list itself says that `enter` chooses.
            let is_key = |word: &str| names_a_key(word) || !opened && word == "enter";
            for word in words.filter(|word| is_key(word)) {
                let key = keys("").of(KeyAction::Menu).first().copied();
                let all = KeyAction::ALL
                    .iter()
                    .flat_map(|it| Keys::default().of(*it).to_vec());
                let named = all.chain(key).find(|it| it.to_string() == word).unwrap();
                assert!(is_own(events_of(named)[0]), "{name}: {word}\n{shown}");
            }
        }
    }
}

/// The literal texts in the code of this crate that is not for tests, with their files.
fn texts_of_the_code() -> Vec<(String, String)> {
    fn files(folder: &Path, all: &mut Vec<std::path::PathBuf>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                files(&path, all);
            } else {
                all.push(path);
            }
        }
    }
    let mut all = Vec::new();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    files(&source, &mut all);
    let mut texts = Vec::new();
    for path in all {
        let name = path
            .strip_prefix(&source)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let is_for_tests = ["tests", "fixtures", "golden.rs", "picture.rs", "clicks.rs"];
        if is_for_tests.iter().any(|part| name.contains(part)) {
            continue;
        }
        let code = fs::read_to_string(&path).unwrap();
        let code = code
            .split("#[cfg(test)]\npub(crate) mod tests {")
            .next()
            .unwrap();
        let code = code
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"));
        let code = code.collect::<Vec<_>>().join("\n");
        // A quote that ends no literal.
        let code = code
            .replace("'\"'", "")
            .replace("\\\\", "")
            .replace("\\\"", "'");
        let literals = code.split('"').skip(1).step_by(2);
        texts.extend(literals.map(|text| (name.clone(), text.to_owned())));
    }
    assert!(texts.len() > 1000, "{}", texts.len());
    texts
}

/// `docs/terminal-ui/keys.md#where-they-count`
#[test]
fn no_text_of_the_code_says_what_the_letter_of_an_action_does() {
    // The dialogs, whose keys cannot be changed.
    let own = [
        ("accounts.rs", "D deletes what is"),
        ("agree.rs", "G goes there."),
        ("rerun_ci.rs", "g runs the gates on this machine"),
    ];
    let mut found = 0;
    for (file, text) in texts_of_the_code() {
        let words: Vec<_> = text.split_whitespace().collect();
        for two in words.windows(2) {
            let does = two[1].trim_end_matches(['.', ',']);
            let does = does.ends_with('s') || ["on", "in", "to"].contains(&does);
            if !names_a_key(two[0]) || !does {
                continue;
            }
            let is_own = own
                .iter()
                .any(|(of, says)| *of == file && text.contains(says));
            assert!(is_own, "{file}: {text}");
            found += usize::from(is_own);
        }
    }
    assert!(found >= own.len(), "{found}");
}

#[test]
fn every_name_in_a_text_is_one_of_an_action() {
    let mut found = 0;
    for (file, text) in texts_of_the_code() {
        for part in text.split('<').skip(1) {
            let Some((name, _)) = part.split_once('>') else {
                continue;
            };
            let letters = |char: char| char.is_ascii_lowercase() || "_/.".contains(char);
            // The branch of a task.
            let is_other = text.contains("nook/<id>") || file == "keys.rs";
            if !name.chars().all(letters) || name.is_empty() || is_other {
                continue;
            }
            let (of, verbs) = name.split_once('.').unwrap_or(("board", name));
            let of = Window::ALL.into_iter().find(|window| window.name() == of);
            let of = of.unwrap_or_else(|| panic!("{file}: {text}"));
            for verb in verbs.split('/') {
                let action = KeyAction::named(verb);
                assert!(action.is_some_and(|it| of.has(it)), "{file}: {text}");
                found += 1;
            }
        }
    }
    assert!(found > 50, "{found}");
}

/// Both the event of a terminal and how the file names it.
#[test]
fn what_a_terminal_sends_is_the_key_that_the_file_names() {
    let shift = KeyModifiers::SHIFT;
    let alt = |char| KeyEvent::new(KeyCode::Char(char), KeyModifiers::ALT);
    for (event, name) in [
        (KeyCode::Char('x').into(), "x"),
        (KeyCode::Char('X').into(), "X"),
        (KeyEvent::new(KeyCode::Char('X'), shift), "X"),
        (KeyEvent::new(KeyCode::Char('?'), shift), "?"),
        (KeyCode::Char(' ').into(), "space"),
        (control('x'), "ctrl+x"),
        (alt('x'), "alt+x"),
        (KeyCode::F(5).into(), "f5"),
        (KeyCode::Tab.into(), "tab"),
        (KeyCode::BackTab.into(), "shift+tab"),
        (KeyEvent::new(KeyCode::BackTab, shift), "shift+tab"),
        (KeyEvent::new(KeyCode::Tab, shift), "shift+tab"),
        (KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL), "ctrl+up"),
        (
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::SUPER),
            "cmd+x",
        ),
        (
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::HYPER),
            "cmd+x",
        ),
        (
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::META),
            "cmd+x",
        ),
        (KeyCode::Enter.into(), "enter"),
        (KeyCode::Backspace.into(), "backspace"),
        (KeyCode::Delete.into(), "delete"),
        (KeyCode::Insert.into(), "insert"),
        (KeyCode::Home.into(), "home"),
        (KeyCode::End.into(), "end"),
        (KeyCode::PageUp.into(), "pageup"),
        (KeyCode::PageDown.into(), "pagedown"),
        (KeyCode::Up.into(), "up"),
        (KeyCode::Down.into(), "down"),
        (KeyCode::Left.into(), "left"),
        (KeyCode::Right.into(), "right"),
    ] {
        assert_eq!(named(event).unwrap().to_string(), name, "{event:?}");
        if name.contains("ctrl+up") || name.contains("cmd") {
            continue;
        }
        // A person who writes it into the file gets what this key does.
        let mut app = board();
        save(&mut app, &format!("[keys.board]\nopen = \"{name}\"\n"));
        press(&mut app, event);
        assert!(app.details.is_some(), "{name}");
    }
    assert_eq!(named(KeyCode::Esc.into()), None);
    assert_eq!(named(KeyCode::Media(MediaKeyCode::Play).into()), None);
}

#[test]
fn a_text_names_the_key_in_use_or_what_else_does_it() {
    use KeyAction::{First, Leave, NextProject, PreviousProject, Projects, Retry, SwitchList};
    let default = Keys::default();
    let changed = keys(
        "first = \"w\"\nretry = \"ctrl+r\"\nfix = []\nnext_project = \"]\"\nprojects = \"f2\"\n\
         leave = \"Q\"\nfind = \"ctrl+f\"\n",
    );
    let without = keys(&none());
    let labels = |action| [&default, &changed, &without].map(|keys| label(keys, action));
    let names = |action| [&default, &changed, &without].map(|keys| name(keys, action));
    assert_eq!(labels(First), ["gg", "ww", ""]);
    assert_eq!(label(&keys("first = \"f3\""), First), "f3");
    assert_eq!(labels(Retry), ["T", "ctrl+r", ""]);
    assert_eq!(names(Retry), ["T", "ctrl+r", ":retry"]);
    assert_eq!(names(Leave), ["q", "Q", "ctrl+c"]);
    assert_eq!(names(SwitchList), ["b", "b", "no key"]);
    // What has no command either is still in the list of keys.
    let listed = |lines| name(&keys(lines), SwitchList);
    assert_eq!(listed("switch_list = []"), "an entry after space");
    let other_menu = "switch_list = []\nmenu = \"f1\"";
    assert_eq!(listed(other_menu), "an entry after f1");
    let near = |keys| pair(keys, NextProject, PreviousProject);
    assert_eq!(near(&default), "ctrl+j/k");
    assert_eq!(near(&changed), "] ctrl+k");
    assert_eq!(near(&keys("previous_project = \"[\"")), "ctrl+j [");
    assert_eq!(pair(&default, First, Projects), "gg ctrl+p");

    let start = |keys| in_the_list(keys, KeyAction::StopProject, "starts it.");
    assert_eq!(start(&default), "ctrl+p and then s starts it.");
    assert_eq!(start(&changed), "f2 and then s starts it.");
    // Whichever window asks, each key is that of where it is pressed.
    let of_both = "projects = \"f2\"\n[keys.projects]\nprojects = \"f3\"\nstop_project = \"x\"";
    let of_both = keys(of_both).on(Window::Projects);
    assert_eq!(start(&of_both), "f2 and then x starts it.");
    let in_words = "In the list of projects, s starts it.";
    assert_eq!(start(&keys("projects = []")), in_words);

    let steps = [KeyAction::Down, KeyAction::Up];
    let moves = |keys: &Keys| [moving(keys, steps, "move")];
    let find = |keys: &Keys| with_find(keys, &moves(keys));
    assert_eq!(find(&default), "j k move  / find");
    assert_eq!(find(&changed), "j k move  ctrl+f find");
    assert_eq!(find(&keys("find = []")), "j k move");
    // A movement of which one half has no key is not worth its room.
    assert_eq!(find(&keys("up = []")), "/ find");
    assert_eq!(find(&without), "");

    let goes = |lines| goes_on(&keys(lines));
    assert_eq!(goes("open = \"o\"\nasked = []"), "i");
    assert_eq!(goes("open = \"o\"\nasked = []\ntalk = []"), "o");
    assert_eq!(goes("open = []\ntalk = []"), "an entry after space");
    let typing = |lines, is_typing| after_typing(&keys(lines), KeyAction::Finish, is_typing);
    assert_eq!([typing("", true), typing("", false)], ["ctrl+g f", "f"]);
    assert_eq!(typing("finish = []", true), "");

    let text = "<retry> or <resume>, <next_project/previous_project> too.";
    assert_eq!(fill(&default, text), "T or t, ctrl+j/k too.");
    assert_eq!(fill(&changed, text), "ctrl+r or t, ] ctrl+k too.");
    assert_eq!(fill(&default, "nothing"), "nothing");
    // The key of a window, whichever keys are given.
    let in_lead = keys("[keys.lead]\ntalk = \"x\"");
    let text = "<talk>, <lead.talk>, <board.down/up>";
    assert_eq!(fill(&in_lead, text), "i, x, j k");
    assert_eq!(fill(&in_lead.on(Window::Lead), text), "x, x, j k");
}

/// In a window without a task, only the command for its agent does not help.
#[test]
fn a_text_names_no_command_for_the_agent_of_a_task_where_there_is_no_task() {
    let without_both = keys("help = []\ntalk = []");
    for (window, talk) in [
        (Window::Board, ":talk"),
        (Window::Lead, "an entry after space"),
    ] {
        let keys = without_both.on(window);
        let named = [KeyAction::Help, KeyAction::Talk].map(|action| name(&keys, action));
        assert_eq!(named, [":help", talk]);
    }
}

#[test]
fn what_a_text_names_instead_of_a_key_is_a_command() {
    let mut found = 0;
    for &action in KeyAction::ALL {
        let Some(command) = command(action) else {
            continue;
        };
        found += 1;
        let mut by_command = board();
        type_keys(&mut by_command, &format!(":{command}\n"));
        let says = format!("{:?}", by_command.bottom);
        assert!(!says.contains("Not a command"), "{command}: {says}");
        // On the board, the key of a talk asks who it is for.
        if action != KeyAction::Talk {
            let mut by_key = board();
            press_default(&mut by_key, action);
            assert_eq!(seen(&by_command), seen(&by_key), "{command}");
        }
    }
    assert_eq!(found, 21);
}

/// `docs/terminal-ui/keys.md#change-the-keys`
#[test]
fn one_line_changes_one_key_and_every_place_names_it() {
    let mut app = board();
    save(&mut app, "[keys.board]\napprove = \"ctrl+y\"\n");
    let says = "~/.nook/ui.toml has changed: keys.board.approve = \"ctrl+y\".";
    assert_eq!(app.bottom, Bottom::done(says));
    app.bottom = Bottom::Keys;

    let row = screen(&mut app, LARGE);
    assert!(row.contains(" ctrl+y approve "), "{row}");
    assert!(row.contains(" r reject "), "{row}");
    assert!(!row.contains(" a approve "), "{row}");

    type_keys(&mut app, " ");
    let list = screen(&mut app, SIZE);
    assert!(list.contains("ctrl+y    approve"), "{list}");
    assert!(list.contains("r         reject"), "{list}");
    press(&mut app, KeyCode::Esc);

    app.help = Some(Topic::Decisions);
    let help = screen(&mut app, SIZE);
    // It is too long to stand beside its text.
    let mut rows = help
        .lines()
        .skip_while(|row| !row.contains("ctrl+y approve"));
    assert!(!rows.next().unwrap().contains("Accepts"), "{help}");
    assert!(
        rows.next().unwrap().contains("Accepts every reason."),
        "{help}"
    );
    let beside = help.lines().find(|row| row.contains("r reject")).unwrap();
    assert!(beside.contains("Says what is wrong."), "{help}");
    press(&mut app, KeyCode::Esc);

    press(&mut app, KeyCode::Char('a'));
    assert!(app.form.is_none());
    press(&mut app, control('y'));
    assert!(app.form.is_some());
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Char('r'));
    assert!(app.form.is_some());
}

#[test]
fn two_actions_that_change_places_do_what_the_other_did() {
    let mut app = board();
    set(&mut app, "approve = \"r\"\nreject = \"a\"");
    let row = screen(&mut app, LARGE);
    assert!(
        row.contains(" r approve ") && row.contains(" a reject "),
        "{row}"
    );
    for (key, action) in [('r', Action::Approve), ('a', Action::Reject)] {
        let mut app = app.clone();
        type_keys(&mut app, &key.to_string());
        let purpose = app.form.unwrap().purpose;
        assert_eq!(purpose, Purpose::Act(action, id(2)));
    }
}

#[test]
fn without_the_row_of_keys_the_list_has_the_keys_in_use_and_they_work() {
    let mut app = board();
    save(
        &mut app,
        "[screen]\nhints = false\n[keys.board]\nmenu = \"f1\"\nhelp = \"f2\"\napprove = \"y\"\n",
    );
    app.bottom = Bottom::Keys;
    let shown = screen(&mut app, SIZE);
    assert!(!shown.contains("f1 keys"), "{shown}");
    // The box below the board is no row of keys.
    assert!(shown.contains("then  y approve"), "{shown}");
    press(&mut app, KeyCode::Char(' '));
    assert!(app.menu.is_none());
    press(&mut app, KeyCode::F(1));
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("y         approve"), "{shown}");
    assert!(shown.contains("f2        what it all means"), "{shown}");
    // The key that opened it closes it.
    press(&mut app, KeyCode::F(1));
    assert!(app.menu.is_none());
    // The same is so for the help.
    press(&mut app, KeyCode::F(2));
    assert!(app.help.is_some());
    press(&mut app, KeyCode::Char('?'));
    assert!(app.help.is_some());
    press(&mut app, KeyCode::F(2));
    assert!(app.help.is_none());
    press(&mut app, KeyCode::Char('y'));
    assert!(app.form.is_some());
}

/// Each button is where its text is, so that a click gets what a person sees.
#[test]
fn a_click_on_a_button_does_the_same_as_its_changed_key() {
    let mut app = board();
    set(&mut app, "approve = \"ctrl+y\"\nreject = []\nhelp = \"f1\"");
    let shown = screen(&mut app, LARGE);
    let rows: Vec<&str> = shown.lines().collect();
    for (action, text) in [
        (KeyAction::Approve, "ctrl+y approve"),
        (KeyAction::Reject, "reject"),
        (KeyAction::Help, " f1 help "),
    ] {
        let place = app.hits.place(&Does::Action(action)).unwrap();
        let row: Vec<char> = rows[usize::from(place.y)].chars().collect();
        let (from, to) = (usize::from(place.x), usize::from(place.right()));
        assert_eq!(row[from..to].iter().collect::<String>(), text);
        let mut by_click = app.clone();
        click(&mut by_click, (place.right() - 1, place.y));
        let mut by_default = board();
        press(&mut by_default, default_of(action));
        assert_ne!(seen(&by_default), seen(&board()));
        assert_eq!(seen(&by_click), seen(&by_default), "{text}");
    }
}

#[test]
fn a_button_is_never_cut_in_its_key() {
    let mut app = board();
    set(
        &mut app,
        "approve = \"shift+tab\"\nprevious_needing = []\nreject = \"pagedown\"",
    );
    let mut counts = BTreeSet::new();
    for width in 20..160 {
        let shown = screen(&mut app, (width, 34));
        let last = shown.lines().last().unwrap();
        let (mut keys, mut count) = (format!("{last} "), 0);
        for button in [" shift+tab approve ", " pagedown reject "] {
            if keys.contains(button) {
                keys = keys.replace(button, "");
                count += 1;
            }
        }
        for part in ["shift", "tab", "page"] {
            assert!(!keys.contains(part), "{width}: {last}");
        }
        counts.insert(count);
    }
    assert_eq!(counts, BTreeSet::from([0, 1, 2]));
}

#[test]
fn a_change_of_the_file_counts_at_once_in_whatever_is_open() {
    let to_y = "[keys.board]\napprove = \"y\"\nleave = \"x\"\n";

    // A dialog stays with what was written, and the key works after it.
    let mut app = board();
    type_keys(&mut app, "rtoo long");
    save(&mut app, to_y);
    let written = app.form.as_ref().unwrap().text.text().to_owned();
    assert!(written.ends_with("too long"), "{written}");
    press(&mut app, KeyCode::Esc);
    press(&mut app, KeyCode::Esc);
    app.form = None;
    type_keys(&mut app, "y");
    assert!(app.form.is_some());

    // The list of keys keeps what is chosen.
    let mut app = board();
    app.menu = Some(Press::Do(KeyAction::Approve));
    save(&mut app, to_y);
    let list = screen(&mut app, SIZE);
    assert!(list.contains("y         approve"), "{list}");
    press(&mut app, KeyCode::Enter);
    assert!(app.form.is_some());

    // What was said does not name a key that does something else by now.
    let said = "Approved task 5. a approves another one.".to_owned();
    for (what, is_gone) in [
        (Bottom::Message(said.clone()), true),
        (Bottom::Wrong(said.clone()), true),
        (
            Bottom::Done {
                text: said,
                since: None,
            },
            true,
        ),
        (Bottom::Message("Approved task 5.".to_owned()), false),
    ] {
        let mut app = board();
        app.bottom = what.clone();
        save(&mut app, to_y);
        assert_eq!(app.bottom != what, is_gone, "{what:?}: {:?}", app.bottom);
    }

    // The question who to talk to waits for its next key.
    let mut app = board();
    type_keys(&mut app, "i");
    assert!(matches!(app.bottom, Bottom::Waits(_)));
    save(&mut app, to_y);
    assert!(matches!(app.bottom, Bottom::Waits(_)));

    // The question whether to leave is answered by the key that it names.
    let mut app = board();
    type_keys(&mut app, "q");
    save(&mut app, to_y);
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("Press x again to leave nook."), "{shown}");
    let mut other = app.clone();
    type_keys(&mut other, "q");
    assert!(!other.leave && other.bottom != Bottom::Leave(LeaveKey::Q));
    let mut without = app.clone();
    type_keys(&mut app, "x");
    assert!(app.leave);
    save(&mut without, "[keys.board]\nleave = []\n");
    let shown = screen(&mut without, SIZE);
    assert!(shown.contains("Press ctrl+c again to leave"), "{shown}");
    press(&mut without, control('c'));
    assert!(without.leave);
}

/// `docs/terminal-ui/keys.md#where-they-count`
#[test]
fn a_person_can_always_go_back_and_leave() {
    let mut app = board();
    set(&mut app, &none());
    let mut dialog = app.clone();
    dialog.menu = Some(Press::Do(KeyAction::Drop));
    press(&mut dialog, KeyCode::Enter);
    assert!(dialog.form.is_some());
    press(&mut dialog, KeyCode::Esc);
    assert!(dialog.form.is_none());

    press(&mut app, KeyCode::Esc);
    let shown = screen(&mut app, SIZE);
    let asks = "Press ctrl+c twice to leave nook.";
    assert!(shown.contains(asks), "{shown}");
    // Its entry in the list asks for the key that works.
    let entries = app.sections().into_iter().flat_map(|it| it.entries);
    let leaves: Vec<_> = entries.filter(|it| it.name == "leave nook").collect();
    assert_eq!(leaves.len(), 1);
    assert_eq!(leaves[0].label, "ctrl+c x2");
    app.menu = leaves[0].key;
    press(&mut app, KeyCode::Enter);
    let shown = screen(&mut app, SIZE);
    let asks = "Press ctrl+c again to leave nook.";
    assert!(shown.contains(asks), "{shown}");
    press(&mut app, control('c'));
    assert!(app.leave);

    // The same if something else does it, such as a click, while it has no key.
    let mut app = board();
    set(&mut app, "leave = []");
    app.press(Press::Do(KeyAction::Leave));
    assert_eq!(app.bottom, Bottom::Leave(LeaveKey::CtrlC));
}

#[test]
fn the_key_to_leave_is_pressed_twice_whichever_it_is() {
    for (line, label) in [("leave = \"x\"", "x x"), ("leave = \"f10\"", "f10 x2")] {
        let mut app = board();
        set(&mut app, line);
        let mut entries = app.sections().into_iter().flat_map(|it| it.entries);
        let entry = entries.find(|it| it.name == "leave nook").unwrap();
        assert_eq!(entry.label, label);
        let key = events_of(app.settings.keys().of(KeyAction::Leave)[0])[0];
        press(&mut app, KeyCode::Char('q'));
        assert_eq!(app.bottom, Bottom::Keys);
        press(&mut app, key);
        assert_eq!(app.bottom, Bottom::Leave(LeaveKey::Q));
        press(&mut app, key);
        assert!(app.leave);
    }
}

/// What the page `topic` of the help says with these lines in the file, in one line.
fn help(topic: Topic, lines: &str) -> String {
    let mut app = blank_app(Scheme::Plain);
    app.keyboard = Keyboard::Exact;
    set(&mut app, lines);
    app.help = Some(topic);
    let shown = screen(&mut app, (120, 60));
    let words = shown.split(|char: char| char.is_whitespace() || char == '│');
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    words.join(" ")
}

/// Its texts were written for the default keys, and some are only true with those.
#[test]
fn the_help_says_only_what_is_true_with_the_keys_in_use() {
    let arrows = "h j k l Move, like the arrows.";
    let mission_control = "ctrl+↑ ↓ The same. On macOS, Mission Control";
    let says = help(Topic::Keys, "");
    assert!(says.contains(arrows), "{says}");
    assert!(!says.contains("h j k l Move. "), "{says}");
    assert!(
        says.contains("gg G Go to the first, and to the last."),
        "{says}"
    );
    let says = help(Topic::Keys, "up = \"w\"");
    assert!(says.contains("h j w l Move. "), "{says}");
    assert!(!says.contains("like the arrows"), "{says}");

    // This one is as wide as the room before the text, which is in the next row then.
    let mut app = board();
    set(&mut app, "retry = \"ctrl+r\"");
    app.help = Some(Topic::Decisions);
    let shown = screen(&mut app, SIZE);
    let mut rows = shown
        .lines()
        .skip_while(|row| !row.contains("ctrl+r retry"));
    assert!(!rows.next().unwrap().contains("It starts over"), "{shown}");
    assert!(rows.next().unwrap().contains("It starts over"), "{shown}");

    let says = help(Topic::Groups, "");
    assert!(says.contains(mission_control), "{says}");
    assert!(says.contains("ctrl+j/k always work."), "{says}");
    let says = help(Topic::Groups, "next_project = \"]\"");
    assert!(!says.contains("ctrl+↑"), "{says}");
    assert!(
        says.contains("] ctrl+k The next one, or the one before."),
        "{says}"
    );
}

/// From the list of projects, whose keys are others than those of the board.
#[test]
fn the_help_names_the_keys_of_the_window_that_a_text_is_about() {
    let says = |topic: Topic, lines: &str| {
        let mut app = board();
        save(&mut app, &format!("[keys.projects]\n{lines}\n"));
        press(&mut app, default_of(KeyAction::Projects));
        assert_eq!(app.top(), Top::Projects);
        app.help = Some(topic);
        let shown = screen(&mut app, (120, 60));
        let words = shown.split(|char: char| char.is_whitespace() || char == '│');
        let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
        words.join(" ")
    };
    let other = "leave = \"x\"\ntalk = \"y\"";
    let keys = says(Topic::Keys, other);
    assert!(keys.contains("On the board, q q too."), "{keys}");
    let github = says(Topic::GitHub, other);
    assert!(github.contains("i talks to it."), "{github}");
    // `:talk` would be about the agent of a task.
    let without = says(Topic::Projects, "talk = []");
    assert!(without.contains("an entry after space"), "{without}");
    assert!(!without.contains(":talk"), "{without}");
}

/// The letters that are left belong to a dialog, and the text beside them says so.
#[test]
fn the_help_names_no_default_key_that_was_changed() {
    let keys = keys(&all_other());
    for topic in Topic::ALL {
        for meaning in topic.page().groups.iter().copied().flatten() {
            let term = fill(&keys, meaning.term);
            for word in term.split(' ').filter(|word| names_a_key(word)) {
                let is_own = [("a", "Agrees to the text"), ("D", "Removes it there.")]
                    .iter()
                    .any(|(key, says)| *key == word && meaning.text.starts_with(says));
                assert!(is_own, "{term}: {}", meaning.text);
            }
        }
    }
}

/// The names of the entries that can be chosen, with their keys.
fn chosen_from(app: &App) -> Vec<(String, String)> {
    let entries = app.sections().into_iter().flat_map(|it| it.entries);
    let entries = entries.filter(|it| it.key.is_some());
    entries.map(|it| (it.label, it.name)).collect()
}

#[test]
fn a_movement_without_a_key_can_be_chosen_in_the_list() {
    let mut app = board();
    set(&mut app, "down = []");
    let all = chosen_from(&app);
    let has = |key: &str, name: &str| all.contains(&(key.to_owned(), name.to_owned()));
    assert!(has("", "one down"), "{all:?}");
    assert!(has("k", "one up"), "{all:?}");
    assert!(!has("gg", "to the first, or to the start"), "{all:?}");
    assert_eq!(app.spaces.shown().selected, Some(id(2)));
    app.menu = Some(Press::Do(KeyAction::Down));
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.spaces.shown().selected, Some(id(1)));
}

/// With the default keys they have the same one, which is that of the search during a search.
#[test]
fn during_a_search_a_new_task_is_in_the_list_only_with_a_key_of_its_own() {
    for (lines, expected) in [
        ("", false),
        ("new = \"f6\"", true),
        ("next_match = \"f6\"", true),
        ("new = \"f6\"\nnext_match = \"f6\"", false),
        ("new = []", true),
    ] {
        let mut app = board();
        type_keys(&mut app, "/why\n");
        set(&mut app, lines);
        let all = chosen_from(&app);
        let is_there = all.iter().any(|(_, name)| name == "new task");
        assert_eq!(is_there, expected, "{lines}");
        assert!(all.iter().any(|(_, name)| name == "next match"), "{lines}");
    }
}

/// What is said after something was done tells the keys that go on from there.
#[test]
fn a_message_names_the_keys_in_use() {
    let lines = "talk = \"f1\"\nclosed = \"f2\"\nfind = \"f3\"\nbehind = \"f4\"\n";
    let said = |lines: &str| {
        let keys = keys(lines);
        [
            crate::app::waits_for_you(id(5), &keys),
            crate::no_resume::said(id(5), &keys),
            crate::prompt_form::why_not(&task(5, TaskState::Failed, "why", 1), &keys),
        ]
    };
    let resumes = "resume = \"f5\"\n";
    let [waits, declined, refused] = said(&format!("{lines}{resumes}"));
    assert!(
        waits.ends_with("On the board, f1 t opens the conversation."),
        "{waits}"
    );
    assert!(declined.ends_with(" f5 resumes it."), "{declined}");
    assert!(
        refused.contains(" f5 resumes it with what you write."),
        "{refused}"
    );
    let [waits, declined, _] = said(&none());
    assert!(
        waits.ends_with("On the board, :talk opens the conversation."),
        "{waits}"
    );
    assert!(declined.ends_with(" :resume resumes it."), "{declined}");
}

/// The number of a task that two projects of a group have.
#[test]
fn how_the_others_are_found_is_said_with_the_key_in_use() {
    for (lines, says) in [
        ("", "This is the one of b. /1 finds the others."),
        (
            "find = \"f3\"",
            "This is the one of b. f3 and then 1 finds the others.",
        ),
        ("find = []", "This is the one of b."),
    ] {
        let one = |name| (name, vec![task(1, TaskState::NeedsReview, "why", 60)]);
        let mut app = all_in_shop(&[one("a"), one("b")]);
        render(&mut app, SIZE.0, SIZE.1);
        set(&mut app, lines);
        type_keys(&mut app, "1");
        let Bottom::Message(said) = &app.bottom else {
            panic!("{:?}", app.bottom);
        };
        assert!(said.ends_with(says), "{said}");
    }
}

/// The list of projects can have a key of its own for the lead, and `:talk` is never about one.
#[test]
fn who_leaves_a_lead_reads_the_key_that_goes_back_to_it_from_there() {
    let in_list = "talk = []\n[keys.projects]\ntalk = \"x\"";
    let in_lead = "[keys.lead]\ntalk = \"x\"";
    for (lines, from_the_list, says) in [
        ("talk = \"f1\"", false, " f1 goes back to it."),
        ("talk = \"f1\"", true, " f1 goes back to it."),
        (in_list, false, " ctrl+p and then x goes back to it."),
        (in_list, true, " x goes back to it."),
        // The one in the conversation is no help outside of it.
        (in_lead, false, " i goes back to it."),
        ("talk = []", false, ""),
        ("talk = []", true, ""),
    ] {
        let mut app = shop_board(Scheme::Plain, SIZE);
        set(&mut app, lines);
        if from_the_list {
            app.give_the_list_the_keys();
        }
        let lead = lead_of_projects(&["app"]);
        talk_to_lead(&mut app, of_group("shop"), SIZE, (lead, "ready"));
        press(&mut app, control('g'));
        press(&mut app, KeyCode::Char('q'));
        let expected = format!("The lead of shop is still there.{says}");
        assert_eq!(app.bottom, Bottom::Message(expected), "{lines}");
    }
}

/// A run after the pull request was opened: it can be closed while the agent works.
#[test]
fn what_a_conversation_offers_can_be_clicked_and_chosen() {
    let talks = Task {
        interactive: true,
        pull_request: Some(pull_request(1)),
        ..task(1, TaskState::Running, "why", 1)
    };
    let mut app = app(Scheme::Plain, vec![talks]);
    render(&mut app, SIZE.0, SIZE.1);
    talk_to(&mut app, 1, SIZE, b"ready");
    press(&mut app, control('g'));
    let shown = screen(&mut app, LARGE);
    let closes = Purpose::Act(Action::Close, id(1));

    let place = app.hits.place(&Does::Action(KeyAction::ClosePullRequest));
    let place = place.unwrap_or_else(|| panic!("{shown}"));
    let mut clicked = app.clone();
    click(&mut clicked, (place.x, place.y));
    assert_eq!(clicked.form.unwrap().purpose, closes);

    let mut chosen = app.clone();
    chosen.menu = Some(Press::Do(KeyAction::ClosePullRequest));
    press(&mut chosen, KeyCode::Enter);
    assert_eq!(chosen.form.unwrap().purpose, closes);

    // What cannot be done yet says so, also with a click.
    app.press(Press::Do(KeyAction::Reject));
    assert!(matches!(app.bottom, Bottom::Wrong(_)), "{:?}", app.bottom);
}

#[test]
fn the_help_has_room_for_every_row_also_with_long_keys() {
    let keys = keys(&all_other());
    for topic in Topic::ALL {
        let says = help(topic, &all_other());
        assert!(!says.contains("a larger window"), "{says}");
        let mut all = topic.page().groups.iter().copied().flatten();
        let last = all.rfind(|it| it.holds_for(Keyboard::Exact, &keys));
        let last = fill(&keys, last.unwrap().text);
        let last = last.split_whitespace().next_back().unwrap();
        assert!(says.contains(last), "{last}: {says}");
    }
    // Without that room, it says so.
    let mut app = blank_app(Scheme::Plain);
    set(&mut app, &all_other());
    app.help = Some(Topic::Decisions);
    let shown = screen(&mut app, (120, 20));
    assert!(shown.contains("a larger window shows more"), "{shown}");
}

#[test]
fn the_key_of_the_help_closes_it_unless_it_does_something_there() {
    for (key, event, closes) in [
        ("tab", KeyCode::Tab.into(), false),
        ("w", KeyCode::Char('w').into(), true),
        // Without `ctrl`, this one goes to the next topic.
        ("ctrl+j", control('j'), true),
    ] {
        let mut app = board();
        let lines = "next_needing = []\nnext_project = []";
        set(&mut app, &format!("{lines}\nhelp = \"{key}\""));
        press(&mut app, event);
        assert_eq!(app.help, Some(Topic::Columns), "{key}");
        press(&mut app, event);
        let expected = (!closes).then_some(Topic::Projects);
        assert_eq!(app.help, expected, "{key}");
    }
    let mut app = board();
    app.help = Some(Topic::Columns);
    press(&mut app, control('y'));
    assert_eq!(app.help, Some(Topic::Columns));
}

/// The conversation with the agent says how to go on typing.
#[test]
fn the_terminal_of_an_agent_names_the_key_that_types() {
    for (lines, says) in [
        ("", "the terminal of the agent, i to type"),
        ("talk = \"f1\"", "the terminal of the agent, f1 to type"),
        ("talk = []", "the terminal of the agent, enter to type"),
    ] {
        let talks = Task {
            interactive: true,
            ..task(1, TaskState::Running, "why", 1)
        };
        let mut app = app(Scheme::Plain, vec![talks]);
        render(&mut app, SIZE.0, SIZE.1);
        talk_to(&mut app, 1, SIZE, b"ready");
        press(&mut app, control('g'));
        set(&mut app, lines);
        let shown = screen(&mut app, SIZE);
        assert!(shown.contains(says), "{shown}");
        press(&mut app, KeyCode::Enter);
        let shown = screen(&mut app, SIZE);
        assert!(!shown.contains(says), "{shown}");
    }
}

/// These texts are open while the file changes.
#[test]
fn the_text_about_another_task_and_about_a_conflict_names_the_key_in_use_at_once() {
    let in_conflict = conflicting_with_base(TaskState::NeedsReview);
    let found = FoundConflicts {
        looked_at: None,
        base: "main".to_owned(),
        tasks: vec![LookedTask {
            task: in_conflict.id,
            commit: in_conflict.commit.clone(),
        }],
        conflicts: vec![Conflict {
            task: in_conflict.id,
            with: None,
            files: vec!["src/api.rs".to_owned()],
            more_files: 0,
        }],
        not_known: Vec::new(),
    };
    let mut conflict = app(Scheme::Plain, vec![in_conflict.clone()]);
    from_daemon(&mut conflict, Update::Message(Response::Conflicts(found)));
    render(&mut conflict, SIZE.0, SIZE.1);
    press(&mut conflict, KeyCode::Enter);
    conflict.settle_details();
    give_results(&mut conflict, results(&in_conflict));
    for (mut app, action, default, does) in [
        (
            related_details(Scheme::Plain, 5),
            KeyAction::Open,
            "enter",
            "opens task",
        ),
        (
            conflict,
            KeyAction::Fix,
            "f",
            "lets the agent of this task solve it.",
        ),
    ] {
        let verb = action.verb();
        let shows = |app: &mut App, key: &str| {
            app.settle_details();
            in_one_line(&screen(app, SIZE)).contains(&format!(" {key} {does}"))
        };
        for _ in 0..20 {
            if !shows(&mut app, default) {
                type_keys(&mut app, "j");
            }
        }
        let is_shown = shows(&mut app, default);
        assert!(is_shown, "{verb}: {}", screen(&mut app, SIZE));
        save(&mut app, &format!("[keys.details]\n{verb} = \"y\"\n"));
        assert!(shows(&mut app, "y") && !shows(&mut app, default), "{verb}");
    }
}

/// The conversation with an agent, or with the lead of a group, beside which the keys are Nook's.
fn beside(window: Window) -> App {
    let mut app = if window == Window::Lead {
        let mut app = shop_board(Scheme::Plain, SIZE);
        let lead = lead_of_projects(&["app"]);
        talk_to_lead(&mut app, of_group("shop"), SIZE, (lead, "ready"));
        app
    } else {
        let talks = Task {
            interactive: true,
            ..task(1, TaskState::Running, "why", 1)
        };
        let mut app = app(Scheme::Plain, vec![talks]);
        render(&mut app, SIZE.0, SIZE.1);
        talk_to(&mut app, 1, SIZE, b"ready");
        app
    };
    press(&mut app, control('g'));
    render(&mut app, SIZE.0, SIZE.1);
    app
}

#[test]
fn only_ctrl_with_g_goes_back_to_an_agent() {
    for window in [Window::Talk, Window::Lead] {
        let mut app = beside(window);
        let before = render(&mut app, SIZE.0, SIZE.1);
        app.asks.clear();
        press(
            &mut app,
            KeyEvent::new(KeyCode::Char('g'), KeyModifiers::ALT),
        );
        assert!(app.asks.is_empty(), "{window:?}");
        assert_eq!(render(&mut app, SIZE.0, SIZE.1), before, "{window:?}");
        press(&mut app, control('g'));
        assert_ne!(render(&mut app, SIZE.0, SIZE.1), before, "{window:?}");
    }
}

#[test]
fn a_key_about_the_result_says_why_nothing_can_be_decided_while_the_agent_works() {
    let mut app = beside(Window::Talk);
    type_keys(&mut app, "r");
    assert!(app.form.is_none());
    assert!(matches!(app.bottom, Bottom::Wrong(_)), "{:?}", app.bottom);
}

/// `window` with the keys, and nothing open above it.
fn in_window(window: Window) -> App {
    let mut app = match window {
        Window::Board | Window::Details => board(),
        Window::Closed => app(Scheme::Plain, like_the_design_with_pull_requests()),
        Window::Talk | Window::Lead => beside(window),
        Window::Projects => shop_board(Scheme::Plain, SIZE),
    };
    render(&mut app, SIZE.0, SIZE.1);
    match window {
        Window::Details => press(&mut app, KeyCode::Enter),
        Window::Closed => type_keys(&mut app, "v"),
        Window::Projects => press(&mut app, control('p')),
        _ => {}
    }
    app.settle_details();
    render(&mut app, SIZE.0, SIZE.1);
    assert_eq!(app.screen().map(Screen::window), Some(window));
    app
}

/// `docs/terminal-ui/keys.md#where-they-count`
#[test]
fn a_table_of_a_window_changes_its_key_there_and_in_no_other_window() {
    for (window, action, text) in [
        (Window::Details, KeyAction::Asked, ""),
        (Window::Closed, KeyAction::Open, " y open "),
        (Window::Talk, KeyAction::Finish, " y "),
        (Window::Lead, KeyAction::OtherPart, " y "),
        (Window::Projects, KeyAction::AddProject, " y add "),
    ] {
        let told = format!("{window:?}");
        let lines = format!("[keys.{}]\n{} = \"y\"", window.name(), action.verb());
        let mut fresh = in_window(window);
        // What fits changes with the size, so all begin with the same one.
        screen(&mut fresh, LARGE);
        let mut by_default = fresh.clone();
        press(&mut by_default, default_of(action));
        assert_ne!(seen(&by_default), seen(&fresh), "{told}");

        let mut app = fresh.clone();
        set(&mut app, &lines);
        let shown = screen(&mut app, LARGE);
        assert!(shown.contains(text), "{told}: {shown}");
        let place = app.hits.place(&Does::Action(action));
        assert!(place.is_some() || text.is_empty(), "{told}: {shown}");
        let mut by_key = app.clone();
        type_keys(&mut by_key, "y");
        assert_eq!(seen(&by_key), seen(&by_default), "{told}");
        if let Some(place) = place {
            let mut by_click = app.clone();
            click(&mut by_click, (place.x, place.y));
            assert_eq!(seen(&by_click), seen(&by_default), "{told}");
        }
        let mut old = app.clone();
        press(&mut old, default_of(action));
        // In a conversation, `f` still says why nothing can be fixed.
        old.bottom = Bottom::Keys;
        assert_eq!(seen(&old), seen(&fresh), "{told}");
        type_keys(&mut app, " ");
        let list = screen(&mut app, SIZE);
        assert!(list.contains(" y         "), "{told}: {list}");

        let others = action.windows().into_iter().filter(|it| *it != window);
        for other in others.filter(|it| *it != Window::Talk) {
            let mut app = in_window(other);
            set(&mut app, &lines);
            assert_eq!(app.action_of(default_of(action)), Some(action), "{told}");
            assert_eq!(app.action_of(KeyCode::Char('y').into()), None, "{told}");
        }
    }
}

#[test]
fn a_line_of_a_window_wins_there_over_one_for_all() {
    let lines = "approve = \"y\"\n[keys.details]\napprove = \"w\"\n[keys.closed]\nopen = \"w\"";
    for (window, key, other) in [(Window::Board, 'y', 'w'), (Window::Details, 'w', 'y')] {
        let mut app = in_window(window);
        set(&mut app, lines);
        let row = screen(&mut app, LARGE);
        assert!(row.contains(&format!(" {key} approve ")), "{row}");
        type_keys(&mut app, &format!("{other}a"));
        assert!(app.form.is_none(), "{window:?}");
        type_keys(&mut app, &key.to_string());
        assert!(app.form.is_some(), "{window:?}");
    }
    // The same key does something else in another window.
    let mut app = in_window(Window::Closed);
    set(&mut app, lines);
    type_keys(&mut app, "w");
    assert!(app.details.is_some());
}

#[test]
fn two_actions_of_one_window_can_change_places() {
    let mut app = in_window(Window::Projects);
    let swapped = "[keys.projects]\nadd_project = \"D\"\nremove_project = \"n\"";
    for (key, other) in [("n", "D"), ("D", "n")] {
        let mut by_default = app.clone();
        type_keys(&mut by_default, other);
        assert_ne!(seen(&by_default), seen(&app));
        let mut changed = app.clone();
        set(&mut changed, swapped);
        type_keys(&mut changed, key);
        assert_eq!(seen(&changed), seen(&by_default), "{key}");
    }
    set(&mut app, swapped);
    let list = chosen_from(&app);
    let add = ("D".to_owned(), "add a project".to_owned());
    assert!(list.contains(&add), "{list:?}");
}

/// `docs/terminal-ui/keys.md#where-they-count`
#[test]
fn esc_goes_back_from_every_window_without_any_key_in_the_file() {
    for window in Window::ALL.into_iter().skip(1) {
        let mut app = in_window(window);
        set(&mut app, &none());
        press(&mut app, KeyCode::Esc);
        let now = app.screen().map(Screen::window);
        assert!(now.is_some() && now != Some(window), "{window:?}: {now:?}");
    }
}

/// `ctrl+g` stays, so the row says it before the key that is in use after it.
#[test]
fn who_types_reads_and_clicks_the_keys_in_use_that_need_a_ctrl_g_first() {
    let mut app = beside(Window::Talk);
    set(&mut app, "[keys.talk]\ndecided = \"y\"\nfinish = \"w\"");
    type_keys(&mut app, "i");
    let row = screen(&mut app, LARGE);
    assert!(row.contains(" ctrl+g y it is decided "), "{row}");
    press(&mut app, control('g'));
    type_keys(&mut app, "yi");
    let row = screen(&mut app, LARGE);
    assert!(row.contains(" ctrl+g w end talk, run gates "), "{row}");

    // In a conversation, `enter` is of the program, whatever opens it.
    let mut lead = beside(Window::Lead);
    set(&mut lead, "[keys.lead]\nopen = \"w\"\ntalk = \"y\"");
    type_keys(&mut lead, "i");
    assert!(!lead.types_to_the_lead());
    type_keys(&mut lead, "w");
    assert!(lead.types_to_the_lead());
    press(&mut lead, control('g'));
    type_keys(&mut lead, "y");
    assert!(lead.types_to_the_lead());
    let before = lead.asks.len();
    type_keys(&mut lead, "yw");
    press(&mut lead, KeyCode::Enter);
    assert!(lead.types_to_the_lead() && lead.menu.is_none());
    assert!(lead.asks.len() >= before);
}

/// In a field, a changed key is a letter like every other one.
#[test]
fn a_changed_key_is_typed_in_a_field_and_a_button_is_not_pressed_behind_it() {
    let mut app = board();
    set(&mut app, "find = \"y\"\ndrop = \"z\"");
    type_keys(&mut app, "yyz");
    let Bottom::Find(field) = &app.bottom else {
        panic!("{:?}", app.bottom);
    };
    assert_eq!(field.text(), "yz");
    render(&mut app, SIZE.0, SIZE.1);
    let hits = &app.hits.places;
    assert!(!hits.iter().any(|(_, does)| matches!(does, Does::Action(_))));
}

/// Its key can be pressed only if it can be read, so the wheel is for what is behind it.
#[test]
fn the_wheel_over_a_button_is_for_what_is_behind_it() {
    let app = &mut board();
    render(app, SIZE.0, SIZE.1);
    let place = app.hits.place(&Does::Action(KeyAction::Closed));
    let help = app.hits.place(&Does::Action(KeyAction::Help)).unwrap();
    assert!(place.is_none(), "no task is closed");
    let found = app.hits.at(Position::new(help.x, help.y), true);
    assert!(!matches!(found, Some((_, Does::Action(_)))), "{found:?}");
}

/// The keys of the terminal UI alone win, and those of the GUI change nothing here.
#[test]
fn only_the_tables_for_the_terminal_count() {
    let mut app = board();
    save(
        &mut app,
        "[keys.board]\napprove = \"y\"\n[tui.keys.board]\napprove = \"z\"\n\
         [gui.keys.board]\nreject = \"cmd+r\"\n",
    );
    app.bottom = Bottom::Keys;
    let row = screen(&mut app, LARGE);
    assert!(
        row.contains(" z approve ") && row.contains(" r reject "),
        "{row}"
    );
    app.event(Event::Key(KeyCode::Char('y').into()));
    assert!(app.form.is_none());
    assert_eq!(app.settings.all().count(), Setting::ALL.len());
    assert!(columns(&row) > 0);
}

/// It has the table of the closed tasks, over which it is read.
#[test]
fn a_changed_key_moves_in_a_conversation_that_is_over_and_goes_back_from_it() {
    let text: Vec<_> = (0..200).map(|line| format!("line {line}\r\n")).collect();
    let mut app = crate::kept::tests::reading(text.concat().as_bytes());
    // Into its middle, so that each movement shows.
    screen(&mut app, SIZE);
    press(&mut app, KeyCode::Char('G'));
    press(&mut app, control('u'));
    press(&mut app, control('u'));
    for (action, default) in [
        (KeyAction::Down, KeyCode::Char('j').into()),
        (KeyAction::Up, KeyCode::Char('k').into()),
        (KeyAction::First, KeyCode::Char('g').into()),
        (KeyAction::Last, KeyCode::Char('G').into()),
        (KeyAction::HalfDown, control('d')),
        (KeyAction::HalfUp, control('u')),
        (KeyAction::Back, KeyCode::Char('q').into()),
    ] {
        let verb = action.verb();
        let mut by_default = app.clone();
        press(&mut by_default, default);
        let expected = seen(&by_default);
        assert_ne!(expected, seen(&app), "{verb}");
        let mut changed = app.clone();
        set(&mut changed, &format!("[keys.closed]\n{verb} = \"y\""));
        press(&mut changed, default);
        assert_eq!(seen(&changed), seen(&app), "{verb}");
        type_keys(&mut changed, "y");
        assert_eq!(seen(&changed), expected, "{verb}");
    }
}

#[test]
fn a_changed_key_finds_text_in_a_conversation_that_is_over_and_the_default_one_does_not() {
    let mut app = crate::kept::tests::reading(b"one\r\ntwo\r\none more\r\n");
    set(&mut app, "find = \"y\"\nnext_match = \"z\"\nhelp = \"f2\"");
    let shown = screen(&mut app, LARGE);
    assert!(
        shown.contains("y find") && !shown.contains("next match"),
        "{shown}"
    );
    // Nothing was looked for yet.
    type_keys(&mut app, "/zN?");
    assert!(matches!(app.bottom, Bottom::Keys) && app.help.is_none());

    type_keys(&mut app, "yone\n");
    let at = |app: &App| app.kept().unwrap().search.clone();
    assert_eq!(at(&app).as_deref(), Some("one"));
    assert!(screen(&mut app, LARGE).contains("z next match"));
    // What is done to a task has no task here.
    app.asks.clear();
    type_keys(&mut app, "at");
    assert!(app.asks.is_empty() && app.form.is_none() && app.talk.is_none());
    app.key(KeyCode::F(2).into());
    assert!(app.help.is_some());
}
