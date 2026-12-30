use std::collections::BTreeMap;
use std::path::PathBuf;

use nook_core::config::OnFail;
use nook_core::event::{AgentNote, SignalKind, StartFailed, Subject};
use nook_core::next_start::StartReason;
use nook_core::note::LastMessage;
use nook_core::pull_request::ReviewVerdict;
use nook_core::status::AgentReport;
use nook_core::task::TaskState;
use nook_core::ui_settings::Look;
use ratatui::crossterm::event::{KeyCode, MouseEventKind};

use super::*;
use crate::app::App;
use crate::details::Pane;
use crate::fixtures::answers::{Asked, all};
use crate::fixtures::*;
use crate::machine::Machine;
use crate::theme::Scheme;
use crate::ui::Does;

const SIZE: (u16, u16) = (120, 34);

fn shown(app: &mut App) -> String {
    screen(app, SIZE)
}

/// The heading of the reasons without its first words, and the lower edge of the text.
fn progress(app: &mut App) -> (String, String) {
    let shown = shown(app);
    let mut lines = shown.lines();
    let heading = lines.find_map(|line| line.split_once("look at  "));
    let (_, heading) = heading.unwrap_or_else(|| panic!("no reasons on:\n{shown}"));
    let heading = heading.split('│').next().unwrap().trim();
    let edge = lines.find_map(|line| line.split_once("╯ ╰─"));
    let (_, edge) = edge.unwrap_or_else(|| panic!("no edge on:\n{shown}"));
    let edge = edge.split('╯').next().unwrap();
    (
        heading.to_owned(),
        edge.trim_matches(|char| char == '─' || char == ' ')
            .to_owned(),
    )
}

/// Reads what is chosen, and draws it.
fn read(app: &mut App) {
    answer(app, &named);
    app.settle_details();
}

/// A task with a signal for each of `paths`, whose first one is shown.
fn of_files(paths: &[String]) -> (Task, Results) {
    let overview = task(1, TaskState::NeedsReview, "protected file changed", 60);
    let files: Vec<_> = { paths.iter() }.map(|path| (&**path, None)).collect();
    let mut results = changed(results(&overview), &["Change it"], &files);
    let signals = paths.iter().map(|path| Signal {
        kind: SignalKind::ProtectedFileChanged,
        subject: Some(Subject::File {
            path: path.clone(),
            line: None,
        }),
        detail: "It is protected".to_owned(),
    });
    results.details.signals = signals.collect();
    (overview, results)
}

fn names(count: usize) -> Vec<String> {
    (1..=count).map(|at| format!("file-{at}")).collect()
}

fn with_files(count: usize) -> App {
    let (overview, results) = of_files(&names(count));
    details_of(Scheme::Dark, overview, results)
}

#[test]
fn enter_in_the_text_goes_through_the_reasons_and_then_says_what_comes_next() {
    let mut app = with_files(3);
    let next = |mark: &str, at| format!("{mark}next ● protected file changed  file-{at}");
    let is = |progress: (String, String), bar: &str, edge: String| {
        assert_eq!(progress, (bar.to_owned(), edge));
    };
    is(progress(&mut app), "━━────  1 of 3", next("", 2));
    // The first `enter` gives the text the keys, and says that it goes on there.
    press(&mut app, KeyCode::Enter);
    is(progress(&mut app), "━━────  1 of 3", next("enter ", 2));
    press(&mut app, KeyCode::Enter);
    read(&mut app);
    is(progress(&mut app), "━━━━──  2 of 3", next("enter ", 3));
    press(&mut app, KeyCode::Enter);
    read(&mut app);
    let all = "all looked at  then  a approve  r reject";
    is(progress(&mut app), "━━━━━━  3 of 3", all.to_owned());

    // Then it has nowhere to go, and does nothing.
    let before = shown(&mut app);
    press(&mut app, KeyCode::Enter);
    assert_eq!(shown(&mut app), before);
    assert!(app.form.is_none());
}

#[test]
fn after_the_last_reason_the_first_one_that_was_not_seen_is_next() {
    let mut app = with_files(4);
    press(&mut app, KeyCode::Char('j'));
    read(&mut app);
    // The third one is chosen, but was not read.
    press(&mut app, KeyCode::Char('j'));
    press(&mut app, KeyCode::Char('j'));
    read(&mut app);
    let (bar, next) = progress(&mut app);
    assert_eq!(bar, "━━━━──━━  3 of 4");
    assert_eq!(next, "next ● protected file changed  file-3");
}

#[test]
fn a_click_on_the_next_reason_goes_there_and_leaves_the_keys_where_they_are() {
    for pane in [Pane::List, Pane::Text] {
        let mut app = with_files(3);
        app.details.as_mut().unwrap().pane = pane;
        shown(&mut app);
        let place = app.hits.place(&Does::NextReason).unwrap();
        // The line of the frame after it does not belong to it.
        let (_, edge) = progress(&mut app);
        assert_eq!(usize::from(place.width), edge.chars().count() + 2);
        click(&mut app, (place.right() - 1, place.y));
        read(&mut app);
        assert_eq!(progress(&mut app).0, "━━━━──  2 of 3");
        assert_eq!(app.details.as_ref().unwrap().pane, pane);
        // The wheel over it moves the text, and `enter` goes on from there.
        mouse(&mut app, MouseEventKind::ScrollDown, (place.x + 1, place.y));
        app.details.as_mut().unwrap().pane = Pane::Text;
        press(&mut app, KeyCode::Enter);
        read(&mut app);
        assert_eq!(progress(&mut app).0, "━━━━━━  3 of 3");
    }
}

/// The bar gets narrower with more reasons, and is left out before it is wrong.
#[test]
fn the_bar_has_a_part_for_each_reason_as_long_as_there_is_room() {
    for (count, bar) in [
        (1, "━━  1 of 1".to_owned()),
        (12, format!("━━{}  1 of 12", "──".repeat(11))),
        (13, format!("━{}  1 of 13", "─".repeat(12))),
        (24, format!("━{}  1 of 24", "─".repeat(23))),
        (25, "1 of 25".to_owned()),
    ] {
        assert_eq!(progress(&mut with_files(count)).0, bar, "{count}");
    }
}

fn chosen(app: &App) -> Option<String> {
    let item = app.details.as_ref()?.current()?;
    item.about.clone()
}

/// Gives the details the same task with a signal for each of these files.
fn now_has(app: &mut App, files: &[&str]) {
    let files: Vec<_> = files.iter().map(|&file| file.to_owned()).collect();
    give_results(app, of_files(&files).1);
    app.settle_details();
}

#[test]
fn if_the_chosen_reason_goes_away_the_next_one_is_chosen() {
    let mut app = with_files(4);
    press(&mut app, KeyCode::Char('j'));
    read(&mut app);
    assert_eq!(chosen(&app).as_deref(), Some("file-2"));
    // Another one that comes before it changes nothing.
    now_has(&mut app, &["new", "file-1", "file-2", "file-3", "file-4"]);
    assert_eq!(chosen(&app).as_deref(), Some("file-2"));
    assert_eq!(progress(&mut app).0, "──━━━━────  2 of 5");
    // The next one can be gone at the same time.
    now_has(&mut app, &["new", "file-1", "file-4"]);
    assert_eq!(chosen(&app).as_deref(), Some("file-4"));
    // After the last one there is no next, and the first one is chosen.
    now_has(&mut app, &["new", "file-1"]);
    assert_eq!(chosen(&app).as_deref(), Some("new"));
}

#[test]
fn another_cause_is_seen_until_a_new_run_a_new_commit_or_something_else_is_recorded() {
    let overview = |why: &str| task(1, TaskState::Failed, why, 60);
    let of = |why: &str, runs: u32, commit: &str| {
        let mut results = checked(results(&overview(why)), "test", 101, OnFail::Fail);
        results.details.commit = Some(commit.to_owned());
        results.details.runs = runs;
        results
    };
    let first = "test: exit code 101";
    for (what, why, runs, commit, is_seen) in [
        ("the same", first, 1, "c0de", true),
        ("another run", first, 2, "c0de", false),
        ("another commit", first, 1, "f00d", false),
        ("another reason", "test: exit code 1", 1, "c0de", false),
    ] {
        let mut app = details_of(Scheme::Dark, overview(first), of(first, 1, "c0de"));
        assert_eq!(progress(&mut app).0, "━━  1 of 1");
        put(
            &mut app,
            Task {
                runs,
                ..overview(why)
            },
        );
        // Its text is not there yet, so nobody has seen it.
        press(&mut app, KeyCode::Char('q'));
        app.open_details();
        app.settle_details();
        give_results(&mut app, of(why, runs, commit));
        let count = if is_seen {
            "━━  1 of 1"
        } else {
            "──  0 of 1"
        };
        assert_eq!(progress(&mut app).0, count, "{what}");
    }
}

#[test]
fn a_review_with_requested_changes_is_what_to_look_at() {
    let requested = ReviewVerdict::ChangesRequested;
    let status = with_review(github(), "mika", requested, false);
    let overview = with_status(1, status, 60);
    let results = results(&overview);
    let mut app = details_of(Scheme::Dark, overview, results);
    let shown = shown(&mut app);
    assert!(shown.contains("▸ the review on PR #40"), "{shown}");
    assert_eq!(progress(&mut app).0, "━━  1 of 1");
    // The pull request is not listed a second time.
    assert!(!shown.contains("│ pull request"), "{shown}");
}

/// The title of `place`, its text, the page that it opens, and whether the text shows what is
/// there, for a task on the machine `on`.
fn says(results: &Results, place: &Place, on: &str) -> (String, String, Option<String>, bool) {
    let told = Told {
        machine: match on {
            "" => Machine::default(),
            name => machine(name),
        },
        ..Told::default()
    };
    let (item, is_shown) = of_place(results, place, &told);
    let text = match &item.show {
        Show::Text(text) => text.clone(),
        Show::Read(Source::Log { step }) => format!("reads the log of {step}"),
        Show::Read(_) => "reads".to_owned(),
        Show::Styled(_) => "the pull request".to_owned(),
    };
    (item.title, text, item.page, is_shown)
}

#[test]
fn of_a_run_the_note_or_the_last_message_is_shown() {
    let mut results = results(&with_status(1, github(), 60));
    let run = |run, message: Option<&str>, note: Option<&str>| AgentReport {
        run,
        last_message: message.map(|text| LastMessage {
            text: text.to_owned(),
            is_cut: false,
        }),
        note: note.map(|text| AgentNote {
            text: text.to_owned(),
            is_cut: false,
            is_complete: true,
            before_sent_back: false,
        }),
        ..results.details.agent_runs[0].clone()
    };
    results.details.agent_runs = vec![
        run(1, Some("I am done"), Some("Look at this")),
        run(2, Some("I am done again"), None),
        run(3, None, None),
    ];
    let nothing = "The agent left no message.";
    for (run, title, text, is_shown) in [
        (1, "note of the agent", "Look at this", true),
        (2, "last message  run 2", "I am done again", true),
        (3, "last message  run 3", nothing, false),
    ] {
        let expected = (title.to_owned(), text.to_owned(), None, is_shown);
        assert_eq!(says(&results, &Place::Message { run }, ""), expected);
    }
}

#[test]
fn a_place_is_shown_or_the_text_says_where_it_is() {
    let overview = with_status(1, github(), 60);
    let results = checked(results(&overview), "test", 101, OnFail::Fail);
    let log = |name: &str, run, files: &[&str]| Place::Log {
        name: name.to_owned(),
        run,
        files: files.iter().map(PathBuf::from).collect(),
    };
    let failed = log(
        "test",
        Some(1),
        &["/logs/check-1.stdout", "/logs/check-1.stderr"],
    );
    let on_github = log("Mu\ntants", None, &["/logs/ci/9.log"]);
    let worktree = Place::Worktree {
        path: PathBuf::from("/work/1"),
    };
    let from_lead = Place::FromLead {
        label: "my\napp".to_owned(),
        text: "the test\nis old".to_owned(),
    };
    for (place, on, title, text, is_shown) in [
        (
            &from_lead,
            "build",
            "what the lead of my app found out",
            "the test\nis old",
            false,
        ),
        (
            &failed,
            "build",
            "log of test",
            "reads the log of check-1",
            true,
        ),
        (
            &on_github,
            "",
            "log of Mu tants",
            "The log of Mu tants is in this file:\n\n/logs/ci/9.log",
            false,
        ),
        (
            &on_github,
            "build",
            "log of Mu tants",
            "The log of Mu tants is in this file on build:\n\n/logs/ci/9.log",
            false,
        ),
        (
            &log("test", Some(2), &["/gone"]),
            "",
            "log of test  run 2",
            "The log of test  run 2 is in this file:\n\n/gone",
            false,
        ),
        (
            &Place::Diff,
            "",
            "what the task changed",
            "Each file is under changes in the list.",
            false,
        ),
        (
            &worktree,
            "",
            "worktree",
            "The worktree is in this directory:\n\n/work/1",
            false,
        ),
        (
            &worktree,
            "build",
            "worktree",
            "The worktree is in this directory on build:\n\n/work/1",
            false,
        ),
    ] {
        let expected = (title.to_owned(), text.to_owned(), None, is_shown);
        assert_eq!(says(&results, place, on), expected);
    }
}

#[test]
fn only_a_page_on_github_is_opened_and_that_of_the_pull_request_is_shown() {
    let results = results(&with_status(1, github(), 60));
    let page = |url: &str| {
        let url = url.to_owned();
        says(&results, &Place::Page { url }, "")
    };
    let job = "https://github.com/yournook/app/actions/runs/1/job/2";
    let there = format!("It is on this page:\n\n{job}");
    let expected = (
        "page of the check".to_owned(),
        there,
        Some(job.to_owned()),
        false,
    );
    assert_eq!(page(job), expected);
    let elsewhere = "https://ci.example.com/2";
    let there = format!("It is on this page:\n\n{elsewhere}");
    let expected = ("page of the check".to_owned(), there, None, false);
    assert_eq!(page(elsewhere), expected);
    let open = results.details.pull_request.as_ref().unwrap();
    let (title, text, opens, is_shown) = page(&open.url);
    assert_eq!((&*title, opens, is_shown), ("pull request #40", None, true));
    assert_eq!(text, "the pull request");
}

/// The details of a task whose check failed on GitHub and has only a page.
fn with_a_page() -> App {
    let overview = with_status(1, test_fails_on_github(), 60);
    let mut results = results(&overview);
    with_needs(&overview, &mut results.details);
    let url = "https://github.com/yournook/app/actions/runs/1/job/2".to_owned();
    let needs_you = results.details.task.needs_you.as_mut().unwrap();
    needs_you.causes[0].look_at.insert(0, Place::Page { url });
    details_of(Scheme::Dark, overview, results)
}

#[test]
fn enter_and_a_click_open_the_page_of_a_check_in_the_browser() {
    let opens = "https://github.com/yournook/app/actions/runs/1/job/2";
    let mut app = with_a_page();
    let shown = shown(&mut app);
    // The pull request can be shown, so it comes first.
    assert!(shown.contains("╭─ pull request #40"), "{shown}");
    let is_open = |app: &App| {
        let mut asks = all(&app.asks).into_iter();
        asks.any(|(_, asked)| asked == Asked::Open(opens.to_owned()))
    };
    assert!(!is_open(&app));
    press(&mut app, KeyCode::Char('j'));
    assert!(!is_open(&app));
    press(&mut app, KeyCode::Enter);
    assert!(is_open(&app));

    let mut app = with_a_page();
    let shown = screen(&mut app, SIZE);
    let row = shown
        .lines()
        .position(|line| line.contains("page of the check"));
    let row = u16::try_from(row.unwrap()).unwrap();
    click(&mut app, (10, row));
    assert!(is_open(&app));
}

/// The text and its lower edge both speak of `enter`, and both are right.
#[test]
fn what_the_text_says_about_enter_is_true_while_another_reason_was_not_seen() {
    let status = with_review(
        test_fails_on_github(),
        "mika",
        ReviewVerdict::ChangesRequested,
        false,
    );
    let overview = with_status(1, status, 60);
    let mut results = results(&overview);
    with_needs(&overview, &mut results.details);
    let url = "https://github.com/yournook/app/actions/runs/1/job/2".to_owned();
    let needs_you = results.details.task.needs_you.as_mut().unwrap();
    assert_eq!(needs_you.causes.len(), 2);
    let page = Place::Page { url: url.clone() };
    needs_you.causes[0].look_at = vec![page];
    let mut app = details_of(Scheme::Dark, overview, results);
    let screen = shown(&mut app);
    assert!(
        screen.contains("enter in the list opens it in the browser."),
        "{screen}"
    );
    let is_open = |app: &App| {
        let mut asks = all(&app.asks).into_iter();
        asks.any(|(_, asked)| asked == Asked::Open(url.clone()))
    };

    press(&mut app, KeyCode::Char('l'));
    let (_, edge) = progress(&mut app);
    assert!(edge.starts_with("enter next ● "), "{edge}");
    // Both say the key in use, and without one the edge says only what is next.
    for (keys, next, opens) in [
        ("[\"y\"]", "y next ● ", "y in the list opens it"),
        ("[]", "next ● ", "an entry after space in the list opens it"),
    ] {
        let mut app = app.clone();
        let file = Look::Text(format!("[keys.details]\nopen = {keys}\n"));
        app.settings_changed(&file, Ok(BTreeMap::new()));
        let (_, edge) = progress(&mut app);
        assert!(edge.starts_with(next), "{edge}");
        let screen = shown(&mut app);
        assert!(screen.contains(opens), "{screen}");
        assert!(!screen.contains("enter in the list"), "{screen}");
    }
    press(&mut app, KeyCode::Enter);
    assert!(!is_open(&app));
    // Back in the list, it does what the text says.
    press(&mut app, KeyCode::Char('h'));
    press(&mut app, KeyCode::Char('g'));
    for _ in 0..9 {
        let current = app.details.as_ref().unwrap().current().unwrap();
        if current.page.is_none() {
            press(&mut app, KeyCode::Char('j'));
        }
    }
    press(&mut app, KeyCode::Enter);
    assert!(is_open(&app));
}

/// What an agent, Git, or GitHub wrote moves nothing on the screen.
#[test]
fn long_wide_and_control_characters_stay_in_their_place() {
    let path = format!(
        "src/{}/{}\u{1b}[2J\u{202e}\u{7}.rs",
        "長い名前".repeat(20),
        "a".repeat(200)
    );
    for size in [(80, 24), (80, 26), SIZE] {
        for count in [1, 9] {
            let paths: Vec<_> = (0..count).map(|at| format!("{path}{at}")).collect();
            let (overview, mut results) = of_files(&paths);
            for found in &mut results.details.signals {
                found.detail = format!("テスト\n\u{1b}[31m{}", "とても長い理由".repeat(30));
            }
            let mut app = details_of(Scheme::Dark, overview, results);
            for _ in 0..2 {
                let screen = screen(&mut app, size);
                let is_plain = |line: &str| !line.chars().any(controls);
                assert!(screen.lines().all(is_plain), "{screen}");
                let rows =
                    { screen.lines() }.filter(|line| line.contains("│┃") || line.contains("╯┃"));
                let ends: Vec<_> = rows
                    .map(|row| crate::text::width(row.rsplit_once('┃').unwrap().0))
                    .collect();
                assert!(ends.len() > 5, "{screen}");
                assert!(ends.iter().all(|end| *end == ends[0]), "{screen}");
                press(&mut app, KeyCode::Enter);
            }
        }
    }
}

/// Two causes can be of the same kind, and both have a place of their own in the list.
#[test]
fn the_keys_reach_every_item_of_every_way() {
    for (number, way) in ways().iter().enumerate() {
        let mut app = details_of_way(way);
        shown(&mut app);
        let at = |app: &App| app.details.as_ref().unwrap().at();
        press(&mut app, KeyCode::Char('G'));
        let last = at(&app).unwrap();
        press(&mut app, KeyCode::Home);
        for expected in 0..=last {
            assert_eq!(at(&app), Some(expected), "way {number}");
            press(&mut app, KeyCode::Char('j'));
        }
    }
}

#[test]
fn a_reason_that_is_too_long_for_the_lines_above_a_log_has_an_item_with_all_of_it() {
    let end = "and this is the end of it";
    for (why, is_long) in [
        ("exit code 101".to_owned(), false),
        (format!("first line\n{end}"), true),
        (format!("{} {end}", "a hook refused it ".repeat(9)), true),
    ] {
        let overview = task(1, TaskState::Failed, &why, 60);
        let results = checked(results(&overview), "test", 101, OnFail::Fail);
        let mut app = details_of(Scheme::Dark, overview, results);
        let screen = shown(&mut app);
        assert_eq!(screen.contains("the whole reason"), is_long, "{screen}");
        // It is no reason of its own.
        assert_eq!(progress(&mut app).0, "━━  1 of 1");
        if is_long {
            press(&mut app, KeyCode::Char('j'));
            let screen = shown(&mut app);
            assert!(screen.contains("╭─ the whole reason"), "{screen}");
            assert!(screen.contains("the end of it"), "{screen}");
        }
    }
}

#[test]
fn a_reason_that_just_fits_above_a_log_has_no_item_of_its_own() {
    let overview = task(1, TaskState::Failed, "exit code 101", 60);
    let mut results = results(&overview);
    with_needs(&overview, &mut results.details);
    let needs_you = results.details.task.needs_you.unwrap();
    let mut cause = needs_you.causes[0].clone();
    cause.detail = Some("x".to_owned());
    let room = SHORT - cause.describe().chars().count() + 1;
    for (length, is_long) in [(room, false), (room + 1, true)] {
        cause.detail = Some("x".repeat(length));
        assert_eq!(whole(&cause, 0).is_some(), is_long, "{}", cause.describe());
    }
}

/// Neither the run of the task nor its commit changes then.
#[test]
fn a_check_that_fails_again_and_another_review_are_new() {
    let failed = |job: u64| {
        let mut status = test_fails_on_github();
        let mut checks = status.checks.iter_mut();
        let test = checks.find(|check| check.name == "test").unwrap();
        test.job = Some(job);
        status
    };
    let cut_off = |job: u64| {
        let mut status = cut_off_on_github(1);
        status.checks.retain(|check| check.times_cut_off() > 0);
        status.checks[0].job = Some(job);
        status
    };
    let passed_beside_cut_off = |job: u64| {
        let mut status = cut_off_on_github(1);
        status.checks.retain(|check| check.name != "Mutants");
        let mut checks = status.checks.iter_mut();
        let passed = checks.find(|check| check.times_cut_off() == 0).unwrap();
        passed.job = Some(job);
        status
    };
    let asked = |id: &str| {
        let requested = ReviewVerdict::ChangesRequested;
        let mut status = with_review(github(), "mika", requested, false);
        id.clone_into(&mut status.reviews[0].id);
        status
    };
    let approved_too = with_review(asked("one"), "kim", ReviewVerdict::Approved, false);
    for (what, before, after, is_seen) in [
        ("the same job", failed(1), failed(1), true),
        ("another job", failed(1), failed(2), false),
        (
            "the same job that was cut off",
            cut_off(1),
            cut_off(1),
            true,
        ),
        ("another job cut off", cut_off(1), cut_off(2), false),
        (
            "another job that passed",
            passed_beside_cut_off(1),
            passed_beside_cut_off(2),
            true,
        ),
        ("the same review", asked("one"), asked("one"), true),
        ("another review", asked("one"), asked("two"), false),
        ("one of somebody else", asked("one"), approved_too, true),
    ] {
        let overview = with_status(1, before, 60);
        let first = results(&overview);
        let mut app = details_of(Scheme::Dark, overview, first);
        assert_eq!(progress(&mut app).0, "━━  1 of 1", "{what}");
        // Meanwhile the user looks at something else.
        press(&mut app, KeyCode::Char('k'));

        let overview = with_status(1, after, 60);
        put(&mut app, overview.clone());
        let mut now = results(&overview);
        with_needs(&overview, &mut now.details);
        give_results(&mut app, now);
        let details = app.details.as_ref().unwrap();
        let seen = details.seen(&app.spaces.shown().looked);
        assert_eq!(seen, [is_seen], "{what}");
    }
}

#[test]
fn nothing_says_that_all_was_looked_at_while_the_last_text_is_read() {
    let mut app = with_files(2);
    press(&mut app, KeyCode::Enter);
    shown(&mut app);
    press(&mut app, KeyCode::Enter);
    let screen = shown(&mut app);
    assert!(screen.contains("1 of 2"), "{screen}");
    assert!(!screen.contains("all looked at"), "{screen}");
    read(&mut app);
    let screen = shown(&mut app);
    assert!(screen.contains("all looked at"), "{screen}");
}

#[test]
fn what_has_no_key_is_whole_in_the_list_also_in_a_small_terminal() {
    let mut app = not_closed(Scheme::Dark);
    let size = (80, 24);
    let shown = screen(&mut app, size);
    let whole = "`nook task clean 12` tries at once to close the task";
    assert!(!shown.contains(whole), "{shown}");
    let is_there = |app: &App| {
        let details = app.details.as_ref().unwrap();
        details.current().unwrap().title == "to do yourself"
    };
    for _ in 0..9 {
        if !is_there(&app) {
            press(&mut app, KeyCode::Char('j'));
        }
    }
    assert!(is_there(&app));
    let shown = screen(&mut app, size);
    assert!(shown.contains(whole), "{shown}");
}

#[test]
fn a_task_that_needs_nobody_has_nothing_to_look_at() {
    let overview = task(1, TaskState::Passed, "every check passed", 60);
    let results = results(&overview);
    let mut app = details_of(Scheme::Dark, overview, results);
    let shown = shown(&mut app);
    assert!(!shown.contains("look at"), "{shown}");
    assert!(!shown.contains("  then  "), "{shown}");
    assert!(shown.contains("j k move"), "{shown}");
}

/// A client can have read a task before the daemon said what changed, or after it.
#[test]
fn what_was_read_counts_only_for_the_task_as_it_is() {
    let overview = task(1, TaskState::Failed, "test: exit code 101", 60);
    let results = checked(results(&overview), "test", 101, OnFail::Fail);
    let app = details_of(Scheme::Dark, overview.clone(), results);
    let details = app.details.as_ref().unwrap();
    let with = |change: &dyn Fn(&mut Task)| {
        let mut overview = overview.clone();
        change(&mut overview);
        details.needs_you(&overview).is_some()
    };
    assert!(with(&|_| {}));
    assert!(!with(&|task| task.runs += 1));
    assert!(!with(&|task| task.state = TaskState::NeedsReview));
    // The same state and run, but one more cause.
    assert!(!with(&|task| {
        task.start_failed = Some(StartFailed {
            why: StartReason::AutoRetry,
            detail: "no room".to_owned(),
        });
    }));
}

/// A gate failed, so nobody decides about the signals now. They are still there to read.
#[test]
fn signals_that_no_reason_is_about_are_listed_on_their_own() {
    let has_them = |overview: Task, results: Results| {
        let app = details_of(Scheme::Dark, overview, results);
        let details = app.details.unwrap();
        assert!(details.has_reasons());
        let mut titles = details.sections.iter().map(|section| &*section.title);
        titles.any(|title| title == "why it needed you")
    };
    let (overview, results) = of_files(&names(1));
    assert!(!has_them(overview, results.clone()));
    let mut failed = checked(results, "test", 101, OnFail::Fail);
    let overview = task(1, TaskState::Failed, "test: exit code 101", 60);
    failed.details.task = overview.clone().into();
    assert!(has_them(overview, failed));
}
