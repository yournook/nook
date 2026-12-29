use std::time::{Duration, Instant};

use nook_core::config::OnFail;
use nook_core::event::{Signal, SignalKind};
use nook_core::protocol::Response;
use nook_core::pull_request::PullRequestCheckOutcome;
use nook_core::task::{Task, TaskState};
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, MouseEventKind};
use ratatui::style::Modifier;

use super::*;
use crate::action::Action;
use crate::app::App;
use crate::app::Update;
use crate::details::Looked;
use crate::fixtures::*;
use crate::keys::letter;
use crate::reader::Results;
use crate::text::width;
use crate::theme::Scheme;
use crate::ui::Does;
use crate::{TICK, patience};

const SIZE: (u16, u16) = (120, 34);
/// Wide enough that nothing is left out.
const LARGE: (u16, u16) = (400, 60);

/// The rows of the box on `shown`, from its upper line on, without its frame.
fn rows_of(shown: &str) -> Vec<String> {
    let lines: Vec<&str> = shown.lines().collect();
    let upper = lines.iter().rposition(|line| line.contains("╭─ task "));
    let upper = upper.unwrap_or_else(|| panic!("no box on:\n{shown}"));
    let (before, _) = lines[upper].split_once("╭─ task ").unwrap();
    let left = before.chars().count();
    let rows = lines[upper..upper + 5].iter();
    let rows = rows.map(|line| line.chars().skip(left).collect::<String>());
    rows.map(|row| row.trim_matches(['│', ' ']).to_owned())
        .collect()
}

fn boxed(app: &mut App, size: (u16, u16)) -> Vec<String> {
    rows_of(&text(&render(app, size.0, size.1)))
}

/// What a key opens, in words.
fn opens(mut app: App, key: char) -> String {
    press(&mut app, KeyCode::Char(key));
    let form = app.form.as_ref().map(|form| form.purpose);
    let behind = app.spaces.shown().behind_asked.len();
    format!("{form:?} {behind} {}", app.talk.is_some())
}

/// The box, the last row, the list of keys, and the keys themselves say the same as the details.
#[test]
fn every_way_to_a_person_is_below_the_board_as_in_the_details() {
    for (number, way) in ways().iter().enumerate() {
        let mut details = details_of_way(way);
        render(&mut details, LARGE.0, LARGE.1);
        let mut board = behind_the_details(details_of_way(way));
        let shown = text(&render(&mut board, LARGE.0, LARGE.1));
        let kinds: Vec<_> = way.needs_you().causes.iter().map(|it| it.kind).collect();
        let told = format!("way {number}, {kinds:?}:\n{shown}");
        let rows = rows_of(&shown);

        let results = board.glance().unwrap();
        let reasons = results.reasons(way.needs_you(), &Looked::default());
        assert!(!reasons.is_empty(), "{told}");
        let listed = details.details.as_ref().unwrap().seen(&Looked::default());
        assert_eq!(reasons.len(), listed.len(), "{told}");
        assert!(rows[1].starts_with("look at  "), "{told}");
        for (item, _) in &reasons {
            let is_there = rows[1..3].iter().any(|row| row.contains(&item.text));
            assert!(is_there, "{}, {told}", item.text);
        }

        // The keys of what goes on, in the order of the core.
        let (_, then) = rows[0]
            .split_once(" then  ")
            .unwrap_or_else(|| panic!("{told}"));
        let mut before = 0;
        for action in way.needs_you().actions.iter().filter(|it| it.goes_on) {
            let by = crate::then::By::of(action.kind).now(&way.task, Some(way.needs_you()));
            let part = match by {
                Some(crate::then::By::Act(action)) => format!("{} ", letter(action)),
                Some(crate::then::By::Talk) => "i ".to_owned(),
                Some(crate::then::By::Behind) => "B ".to_owned(),
                _ => nook_client::text::one_line(&action.does),
            };
            let at = then.find(&part).unwrap_or_else(|| panic!("{part}, {told}"));
            assert!(at >= before, "{part}, {told}");
            before = at;
        }

        let labels = |app: &App| {
            let entries = app.sections().into_iter().flat_map(|it| it.entries);
            let labels = entries.map(|it| it.label).filter(|it| it.len() == 1);
            labels.collect::<Vec<_>>()
        };
        let (in_the_details, on_the_board) = (labels(&details), labels(&board));
        // On the board, it asks who to talk to.
        assert!(on_the_board.contains(&"i".to_owned()), "{told}");
        assert!(board.hits.button(KeyCode::Char('i')).is_some(), "{told}");
        for action in Action::ALL.map(letter).into_iter().chain(['B']) {
            let is_in = |labels: &[String]| labels.contains(&action.to_string());
            assert_eq!(
                is_in(&on_the_board),
                is_in(&in_the_details),
                "the list and {action}, {told}"
            );
            // A merge that is not possible now has a button in the details that says why.
            let has = |app: &App| app.hits.button(KeyCode::Char(action)).is_some();
            if action != 'm' || !Action::merge_waits(&way.task) {
                assert_eq!(has(&board), has(&details), "a button {action}, {told}");
            }
            if has(&board) {
                let by_details = opens(details.clone(), action);
                assert_eq!(opens(board.clone(), action), by_details, "{action}, {told}");
            }
        }
    }
}

/// `text` in at most `room` columns, as a title.
fn cut(text: &str, room: usize) -> String {
    if text.len() <= room {
        return text.to_owned();
    }
    let kept = room.saturating_sub(1).min(text.len());
    let end = if room > 0 { "…" } else { "" };
    format!("{}{end}", &text[..kept])
}

#[test]
fn the_title_gives_way_down_to_a_rest_and_then_what_comes_last_is_left_out_whole() {
    let mut app = behind_the_details(six_reasons(Scheme::Plain));
    render(&mut app, SIZE.0, SIZE.1);
    let overview = app.spaces.shown().selected_task().unwrap();
    let keys = app.settings.keys();
    let then = Then::read(app.glance().unwrap(), overview, 0, false, keys).unwrap();
    for title in ["x".repeat(200), "x".repeat(10)] {
        for columns in 10..90_u16 {
            let area = Rect::new(0, 0, columns, 4);
            let mut buffer = Buffer::empty(area);
            draw_in(&mut buffer, app.look(), |ui| {
                frame(ui, area, (&title, Hue::Blue), Some(&then), true);
            });
            let shown = text(&buffer).lines().next().unwrap().to_owned();
            let columns = usize::from(columns);
            let ways = ["then  a approve  r reject", "then  a approve"];
            let mut fits = ways
                .into_iter()
                .filter(|way| title.len().min(24) + way.len() + 9 <= columns);
            let (title, end) = match fits.next() {
                Some(way) => (cut(&title, columns - 9 - way.len()), format!(" {way} ─╮")),
                None => (cut(&title, columns - 6), "╮".to_owned()),
            };
            let begin = format!("╭─ {title} ");
            let line = "─".repeat(columns - width(&begin) - width(&end));
            assert_eq!(shown, format!("{begin}{line}{end}"));
        }
        // Without any room, nothing goes wrong.
        for columns in 0..10 {
            let area = Rect::new(0, 0, columns, 4);
            let mut buffer = Buffer::empty(Rect::new(0, 0, 10, 4));
            draw_in(&mut buffer, app.look(), |ui| {
                let inside = frame(ui, area, (&title, Hue::Blue), Some(&then), true);
                look_at(ui, inside, &[], "");
            });
            assert!(!text(&buffer).contains("then"));
        }
    }
}

#[test]
fn a_sentence_is_there_whole_or_not_at_all() {
    let does = "free a place on the disk of the machine";
    let mut app = failed_with(Scheme::Plain, vec![by_hand_does(does)]);
    assert!(boxed(&mut app, SIZE)[0].contains(&format!(" then  {does} ─╮")));

    let long = "free a place on the disk of the machine that has the worktrees of this project";
    let mut app = failed_with(Scheme::Plain, vec![by_hand_does(long)]);
    let upper = &boxed(&mut app, SIZE)[0];
    assert!(!upper.contains("then"), "{upper}");
    assert!(boxed(&mut app, (160, 40))[0].contains(long));
}

/// Where `then` begins on the screen, with a key after it.
fn place_of_then(shown: &str) -> (u16, u16) {
    let mut lines = shown.lines().enumerate();
    let place = lines.find_map(|(y, line)| Some((line.split_once(" then  ")?.0, y)));
    let (before, y) = place.unwrap_or_else(|| panic!("no then on:\n{shown}"));
    let x = before.chars().count() + 1;
    (u16::try_from(x).unwrap(), u16::try_from(y).unwrap())
}

#[test]
fn a_key_after_then_can_be_clicked_only_while_the_board_has_the_keys() {
    let mut app = behind_the_details(six_reasons(Scheme::Dark));
    let (x, y) = place_of_then(&text(&render(&mut app, SIZE.0, SIZE.1)));
    // `then`, two empty cells, and the last letter of `a approve`.
    let approve = (x + 6, y);
    let last = (x + 6 + 8, y);
    let is_bold = |app: &mut App| {
        mouse(app, MouseEventKind::Moved, last);
        render(app, SIZE.0, SIZE.1)[last]
            .modifier
            .contains(Modifier::BOLD)
    };
    let key_at = |app: &App| {
        let mut places = app.hits.places.iter().rev();
        let place = places.find(|(area, _)| area.contains(last.into()));
        place.is_some_and(|(_, does)| matches!(does, Does::Action(_)))
    };
    assert!(is_bold(&mut app) && key_at(&app));
    for place in [approve, last] {
        let mut app = app.clone();
        click(&mut app, place);
        assert!(app.form.is_some(), "{place:?}");
    }
    for beside in [(x + 5, y), (x + 6 + 9, y)] {
        let mut app = app.clone();
        click(&mut app, beside);
        assert!(app.form.is_none(), "{beside:?}");
    }

    // In a field it would be a letter, and the list of projects has other keys.
    for keys in ["/", ":", "\u{10}"] {
        let mut app = app.clone();
        press_keys(&mut app, keys);
        assert!(!is_bold(&mut app) && !key_at(&app), "{keys:?}");
        click(&mut app, last);
        assert!(app.form.is_none(), "{keys:?}");
    }
}

/// A reason with this name and this text beside it.
fn reason(name: &str, beside: &str, was_seen: bool) -> (Item, bool) {
    let overview = task(1, TaskState::Failed, "test: exit code 101", 60);
    let mut results = checked(results(&overview), "test", 101, OnFail::Fail);
    with_needs(&overview, &mut results.details);
    let needs_you = results.details.task.needs_you.clone().unwrap();
    let (mut item, _) = results.reasons(&needs_you, &Looked::default()).remove(0);
    item.text = name.to_owned();
    item.beside = beside.to_owned();
    item.about = None;
    (item, was_seen)
}

/// The two rows of `look at` with these reasons, in a box of this width.
fn drawn(reasons: &[(Item, bool)], columns: u16) -> [String; 2] {
    drawn_after("", reasons, columns)
}

/// The same after what has to be known first.
fn drawn_after(first: &str, reasons: &[(Item, bool)], columns: u16) -> [String; 2] {
    let area = Rect::new(0, 0, columns, 2);
    let mut buffer = Buffer::empty(area);
    draw_in(&mut buffer, blank_app(Scheme::Plain).look(), |ui| {
        look_at(ui, area, reasons, first);
    });
    let shown = text(&buffer);
    let mut rows = shown.lines().map(str::to_owned);
    [(); 2].map(|()| rows.next().unwrap_or_default())
}

#[test]
fn several_reasons_take_two_rows_and_the_rest_is_said_at_the_end() {
    let [one, two, three, four, five] = [
        ("aa", "bb"),
        ("cc", "dd"),
        ("ee", "ff"),
        ("ggggg", ""),
        ("hh", "ii"),
    ]
    .map(|(name, about)| reason(name, about, name == "cc"));

    // Two of 7 columns with 3 between them, after 9 and before 2.
    assert_eq!(
        drawn(&[one.clone(), two.clone()], 28),
        ["look at  ● aa bb   ○ cc dd", ""]
    );
    assert_eq!(
        drawn(&[one.clone(), two.clone()], 27),
        ["look at  ● aa bb", "         ○ cc dd"]
    );
    let four = [one, two, three, four];
    assert_eq!(
        drawn(&four, 28),
        ["look at  ● aa bb   ○ cc dd", "         ● ee ff   ● ggggg"]
    );
    let five = [&four[..], &[five]].concat();
    assert_eq!(
        drawn(&five, 28),
        ["look at  ● aa bb   ○ cc dd", "         ● ee ff   ● ggggg …"]
    );
}

/// The space between the two counts too.
#[test]
fn what_one_of_several_reasons_is_about_is_cut_to_what_its_name_leaves_of_the_row() {
    let first = reason("a gate", "fourteen chars", false);
    let both = [first, reason("cc", "", false)];
    // 9 for the label, 2 for the end, 2 for the mark, and 6 and 1 for the name.
    assert_eq!(
        drawn(&both, 9 + 2 + 2 + 7 + 14),
        ["look at  ● a gate fourteen chars", "         ● cc"]
    );
    let [cut, second] = drawn(&both, 9 + 2 + 2 + 7 + 13);
    assert!(
        cut.starts_with("look at  ● a gate f") && cut.contains('…'),
        "{cut}"
    );
    assert_eq!(second, "         ● cc");
}

#[test]
fn what_one_of_several_reasons_is_about_has_34_columns_and_that_of_a_single_one_both_rows() {
    let words = "word ".repeat(20);
    let words = words.trim();
    let several = drawn(
        &[reason("aa", words, false), reason("cc", "dd", false)],
        120,
    );
    let about = "word word word word word word wor…";
    assert_eq!(width(about), 34);
    assert_eq!(several[0], format!("look at  ● aa {about}   ● cc dd"));

    let [first, second] = drawn(&[reason("aa", words, true)], 60);
    assert_eq!(first, format!("look at  ○ aa {}", ["word"; 9].join(" ")));
    let [below, _] = drawn(&[reason("aa", "bb", true)], 60);
    assert_eq!(below, "look at  ○ aa bb");
    assert!(second.starts_with("           word word "), "{second:?}");
    assert!(second.ends_with('…') && width(&second) <= 60, "{second:?}");
}

#[test]
fn a_path_that_does_not_fit_beside_the_name_is_in_the_second_row_with_its_end() {
    let shown = |signal| {
        let overview = task(1, TaskState::NeedsReview, "a test changed", 60);
        let mut results = results(&overview);
        results.details.signals = vec![signal];
        with_needs(&overview, &mut results.details);
        let needs_you = results.details.task.needs_you.clone().unwrap();
        let (mut item, _) = results.reasons(&needs_you, &Looked::default()).remove(0);
        item.text = "aa".to_owned();
        // After `look at  ● `, 40 columns are left.
        drawn(&[(item, false)], 51)
    };
    let of = |subject| shown(signal(SignalKind::TestWeakened, Some(subject), "why"));
    let path = |length: usize| format!("{}/the_end.rs", "x".repeat(length - 11));
    let before = " ".repeat(11);
    let beside = format!("look at  ● aa {}", path(37));
    assert_eq!(of(file(&path(37))), [beside, String::new()]);
    for length in [38, 40] {
        let whole = format!("{before}{}", path(length));
        assert_eq!(of(file(&path(length))), ["look at  ● aa".to_owned(), whole]);
    }
    let end = format!("{before}…{}/the_end.rs", "x".repeat(28));
    assert_eq!(of(file(&path(70))), ["look at  ● aa".to_owned(), end]);

    // A sentence begins beside the name, and fills both rows.
    let [first, second] = shown(Signal {
        detail: "word ".repeat(30),
        ..moved_tests()
    });
    assert_eq!(first, format!("look at  ● aa {}", ["word"; 7].join(" ")));
    assert!(second.trim().starts_with("word word word word word"));
    assert!(second.ends_with('…'), "{second}");
}

#[test]
fn what_is_said_first_leaves_half_of_the_room_to_the_reasons() {
    let reasons = [reason("lint", "", false)];
    let [row, _] = drawn_after("the branch was rewritten", &reasons, 40);
    assert_eq!(row.trim_end(), "look at  the branch was…  ● lint");
}

/// Everything else is about the commit from before them.
#[test]
fn what_a_person_committed_since_is_said_before_the_reasons() {
    let (overview, results) = failed(1);
    let mut app = answered(Scheme::Plain, with_new_commits(overview), results);
    let rows = boxed(&mut app, SIZE);
    let note = app.spaces.shown().selected_task().map(crate::by_hand::note);
    let note = note.flatten().unwrap();
    let expected = format!("look at  {note}  ● ");
    assert!(rows[1].starts_with(&expected), "{expected}: {rows:?}");
    // In little room, the reason still has half of it.
    let rows = boxed(&mut app, (110, 34));
    assert!(rows[1].contains('●'), "{rows:?}");
}

#[test]
fn how_old_the_words_of_github_are_is_said_before_the_reasons() {
    let failing = with_check(github(), "lint", PullRequestCheckOutcome::Failed);
    let overview = unreachable_for(with_status(1, failing, 60), 12 * 60 + 30);
    let results = results(&overview);
    let mut app = answered(Scheme::Plain, overview, results);
    let rows = boxed(&mut app, SIZE);
    assert!(
        rows[1].starts_with("look at  as of 12m ago  ● "),
        "{rows:?}"
    );
}

#[test]
fn a_reason_whose_words_changed_is_not_said_until_the_next_answer() {
    let failing = |name: &str| with_check(github(), name, PullRequestCheckOutcome::Failed);
    let overview = with_status(1, failing("lint"), 60);
    let first = results(&overview);
    let mut app = answered(Scheme::Plain, overview, first);
    let rows = boxed(&mut app, SIZE);
    assert!(
        rows[0].contains(" then ") && rows[1].contains("lint"),
        "{rows:?}"
    );

    observe(&mut app, 1, failing("build"));
    let rows = boxed(&mut app, SIZE);
    let all = rows.concat();
    assert!(
        !all.contains("lint") && !all.contains("look at"),
        "{rows:?}"
    );
    assert!(rows[1].contains("build"), "{rows:?}");

    let now = app.spaces.shown().selected_task().unwrap().clone();
    give_results(&mut app, results(&now));
    let rows = boxed(&mut app, SIZE);
    assert!(
        rows[1].starts_with("look at  ● ") && rows[1].contains("build"),
        "{rows:?}"
    );
}

#[test]
fn a_name_that_is_wider_than_the_row_is_cut() {
    let long = reason("aaaaaaaaaaaaaaaaaaaa", "bb", false);
    let two = [long.clone(), long.clone()];
    let [first, second] = drawn(&two, 25);
    assert_eq!(first, "look at  ● aaaaaaaaaaa…");
    assert_eq!(second, "         ● aaaaaaaaaaa…");
    let [first, _] = drawn(&[long], 25);
    assert!(first.starts_with("look at  ● aaaaaaaaaa"), "{first}");
}

#[test]
fn requested_changes_have_the_review_as_the_reason_with_its_number_as_a_link() {
    let overview = with_status(12, mika_asks_for_changes(), 3600);
    let results = results(&overview);
    let mut app = answered(Scheme::Plain, overview, results);
    let row = &boxed(&mut app, SIZE)[1];
    assert!(row.starts_with("look at  ● the review on PR #"), "{row}");
    assert!(row.contains("mika"), "{row}");
    let mut places = app.hits.places.iter();
    // The card and the box.
    let below = places.any(|(area, does)| matches!(does, Does::Number(_)) && area.y >= 27);
    assert!(below);
}

#[test]
fn what_was_seen_in_the_details_is_seen_below_the_board_until_the_next_run() {
    let mut app = six_reasons(Scheme::Plain);
    render(&mut app, SIZE.0, SIZE.1);
    let mut app = behind_the_details(app);
    let rows = boxed(&mut app, (160, 40));
    assert!(rows[1].starts_with("look at  ○ "), "{rows:?}");
    assert_eq!(rows[1..3].concat().matches('○').count(), 1, "{rows:?}");

    let (tasks, mut results) = like_the_design();
    let id = results.details.task.id;
    let again = tasks.into_iter().find(|task| task.id == id).unwrap();
    let runs = again.runs + 1;
    put(&mut app, Task { runs, ..again });
    results.details.runs = runs;
    give_results(&mut app, results);
    let rows = boxed(&mut app, (160, 40));
    assert!(rows[1].starts_with("look at  ● "), "{rows:?}");
    assert!(!rows.concat().contains('○'), "{rows:?}");
}

fn failed(id: u64) -> (Task, Results) {
    let overview = task(id, TaskState::Failed, "test: exit code 101", 60);
    let results = checked(results(&overview), "test", 101, OnFail::Fail);
    (overview, results)
}

#[test]
fn before_an_answer_and_after_the_task_went_on_the_box_has_only_what_is_true_now() {
    let (overview, results) = failed(1);
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    let is_plain = |rows: &[String]| {
        let all = rows.concat();
        assert!(!all.contains("look at") && !all.contains("then"), "{all}");
    };
    let rows = boxed(&mut app, SIZE);
    is_plain(&rows);
    assert_eq!(rows[1], "test: exit code 101");

    give_results(&mut app, results);
    let rows = boxed(&mut app, SIZE);
    assert!(rows[0].contains(" then  f fix ─╮"), "{rows:?}");
    assert!(rows[1].starts_with("look at  ● "), "{rows:?}");
    assert!(rows[1].contains("exit code 101"), "{rows:?}");

    // Somebody else had it fixed.
    let runs = Task {
        state: TaskState::Running,
        runs: 2,
        reason: "a fix started".to_owned(),
        ..overview.clone()
    };
    put(&mut app, runs);
    is_plain(&boxed(&mut app, SIZE));

    // It came back for something else.
    let stopped = Task {
        state: TaskState::Error,
        reason: "agent: exit code 1".to_owned(),
        previous_state: Some(TaskState::Running),
        runs: 2,
        ..overview
    };
    put(&mut app, stopped);
    let rows = boxed(&mut app, SIZE);
    is_plain(&rows);
    assert_eq!(rows[1], "agent: exit code 1");
}

#[test]
fn a_task_that_needs_nobody_says_how_it_is_and_nothing_of_its_old_signals() {
    let (overview, results) = several_signals();
    let approved = Task {
        state: TaskState::Passed,
        reason: "approved".to_owned(),
        ..overview
    };
    assert_eq!(approved.causes(), []);
    let mut app = answered(Scheme::Plain, approved, results);
    let rows = boxed(&mut app, SIZE);
    assert_eq!(rows[1], "approved");
    assert!(!rows.concat().contains("then"), "{rows:?}");
    assert!(rows[3].starts_with("gates  "), "{rows:?}");
}

/// Two tasks in the list, of which task 2 is above, chosen, and was just drawn.
fn list() -> App {
    let tasks = vec![failed(1).0, failed(2).0];
    let mut app = app(Scheme::Plain, tasks);
    render(&mut app, 80, 24);
    app.settle_details();
    app
}

fn at(app: &mut App, millis: u64) {
    render_at(app, now() + Duration::from_millis(millis), (80, 24));
}

#[test]
fn the_list_reads_what_helps_once_the_choice_stands_still() {
    let mut app = list();
    at(&mut app, 0);
    assert_eq!(app.wanted(), None);
    assert_eq!(patience(&app, Instant::now()), Duration::from_millis(200));
    at(&mut app, 150);
    assert_eq!(app.wanted(), None);
    assert_eq!(patience(&app, Instant::now()), Duration::from_millis(50));

    // Somebody who moves on asks for nothing.
    press(&mut app, KeyCode::Char('j'));
    app.settle_details();
    assert_eq!(app.wanted(), None);
    at(&mut app, 160);
    at(&mut app, 359);
    assert_eq!(app.wanted(), None);
    at(&mut app, 360);
    let wanted = app.wanted().unwrap();
    assert_eq!(wanted.task.get(), 1);
    assert_eq!(patience(&app, Instant::now()), TICK);
    // It is one request, however long it takes.
    at(&mut app, 5000);
    assert_eq!(app.wanted(), Some(wanted));

    give_results(&mut app, failed(1).1);
    let shown = text(&render(&mut app, 80, 24));
    assert!(shown.contains("enter open   f fix   i talk"), "{shown}");
    // The board has a box, which is read at once.
    press(&mut app, KeyCode::Char('k'));
    app.settle_details();
    render(&mut app, SIZE.0, SIZE.1);
    assert_eq!(app.wanted().unwrap().task.get(), 2);
}

#[test]
fn a_clock_that_was_set_back_does_not_keep_the_list_from_reading() {
    let mut app = list();
    at(&mut app, 5000);
    // The time of the first drawing was before that.
    press(&mut app, KeyCode::Char('j'));
    app.settle_details();
    at(&mut app, 5000);
    assert_eq!(app.wanted(), None);
    at(&mut app, 0);
    assert_eq!(app.wanted().unwrap().task.get(), 1);
}

#[test]
fn the_list_reads_nothing_for_a_task_that_needs_nobody() {
    let mut app = app(
        Scheme::Plain,
        vec![task(1, TaskState::Queued, "waits for a slot", 60)],
    );
    render(&mut app, 80, 24);
    app.settle_details();
    at(&mut app, 0);
    at(&mut app, 5000);
    assert_eq!(app.wanted(), None);
    assert_eq!(patience(&app, Instant::now()), TICK);
}

/// The same reading is for the box and for the details, so an answer that something else changed
/// is asked for once.
#[test]
fn the_box_is_read_again_when_something_else_changes_what_helps() {
    let (overview, results) = failed(1);
    let mut app = answered(Scheme::Plain, overview, results);
    render(&mut app, SIZE.0, SIZE.1);
    let before = app.wanted().unwrap().revision;
    from_daemon(&mut app, Update::Message(Response::Pong));
    assert_eq!(app.wanted().unwrap().revision, before);
    from_daemon(
        &mut app,
        Update::Message(Response::ProjectStop { stop: None }),
    );
    assert_ne!(app.wanted().unwrap().revision, before);
}
