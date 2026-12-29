use nook_core::cause::{Action as Helps, CauseKind};
use nook_core::config::OnFail;
use nook_core::event::StartFailed;
use nook_core::next_start::StartReason;
use nook_core::protocol::Response;
use nook_core::task::{Task, TaskState};
use nook_core::usage::LimitKind;
use ratatui::crossterm::event::MouseEventKind;
use ratatui::style::Modifier;

use super::*;
use crate::app::{App, Update};
use crate::fixtures::*;
use crate::form::Purpose;
use crate::reader::Results;
use crate::theme::Scheme;

/// Wide enough that nothing is left out.
const LARGE: (u16, u16) = (400, 60);
const SIZE: (u16, u16) = (120, 34);

fn screen(app: &mut App, size: (u16, u16)) -> String {
    text(&render(app, size.0, size.1))
}

/// The row of large buttons, or the one of the keys, from `then` on.
fn row_of(screen: &str) -> &str {
    let mut lines = screen.lines().rev();
    let row = lines.find_map(|line| line.split_once("┃  then  ")?.1.split('┃').next());
    row.unwrap_or_else(|| panic!("no row of buttons on:\n{screen}"))
}

/// The line below the large buttons.
fn below(screen: &str) -> &str {
    let mut lines = screen.lines();
    lines.find(|line| line.contains("┃  then  ")).unwrap();
    let mut parts = lines.next().unwrap().split('┃');
    parts.nth(1).unwrap().trim()
}

/// What the state line says comes next.
fn next(screen: &str) -> &str {
    let line = screen.lines().find(|line| line.contains(" you ─")).unwrap();
    let after = line.split(" PR ").nth(1).unwrap();
    after.split('┃').next().unwrap().trim()
}

/// What a key opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opens {
    Dialog(Action),
    Talk,
    Behind,
}

/// What does it in the terminal UI, or `None` if a person does it elsewhere.
fn key_of(kind: ActionKind) -> Option<(char, Opens)> {
    let (key, action) = match kind {
        ActionKind::Attach => return Some(('i', Opens::Talk)),
        ActionKind::Behind => return Some(('B', Opens::Behind)),
        ActionKind::Approve => ('a', Action::Approve),
        ActionKind::Reject => ('r', Action::Reject),
        ActionKind::Fix => ('f', Action::Fix),
        ActionKind::Resume => ('t', Action::Resume),
        ActionKind::Retry => ('T', Action::Retry),
        ActionKind::Recheck | ActionKind::MoreTime => ('c', Action::Recheck),
        ActionKind::RerunCi => ('c', Action::RerunCi),
        ActionKind::Update => ('U', Action::Update),
        ActionKind::OpenPullRequest => ('p', Action::PullRequest),
        ActionKind::Change => ('C', Action::Change),
        ActionKind::Drop => ('D', Action::Drop),
        ActionKind::CorrectOther
        | ActionKind::CorrectSettings
        | ActionKind::Wait
        | ActionKind::OnGitHub
        | ActionKind::Clean => return None,
    };
    Some((key, Opens::Dialog(action)))
}

fn opened(app: &App) -> Option<Opens> {
    let form = app.form.as_ref().map(|form| match form.purpose {
        Purpose::Act(action, _) => Opens::Dialog(action),
        other => panic!("{other:?}"),
    });
    // That dialog opens once the daemon has answered.
    let mut asked = app.spaces.shown().behind_asked.values();
    let behind = asked.any(|is_wanted| *is_wanted).then_some(Opens::Behind);
    let talk = app.talk.as_ref().map(|_| Opens::Talk);
    form.or(behind).or(talk)
}

/// A new cause or action has to be drawn, and its key has to do what is written.
#[test]
fn every_way_to_a_person_is_drawn_as_the_core_says() {
    for (number, way) in ways().iter().enumerate() {
        let needs_you = way.needs_you();
        let kinds: Vec<_> = needs_you.causes.iter().map(|cause| cause.kind).collect();
        let mut app = details_of_way(way);
        let shown = screen(&mut app, LARGE);
        let told = format!("way {number}, {kinds:?}:\n{shown}");

        for cause in &needs_you.causes {
            // The signals say it with more words.
            let is_about_signals = matches!(
                cause.kind,
                CauseKind::Review
                    | CauseKind::NoteLeft
                    | CauseKind::NothingChanged
                    | CauseKind::ResultChanged
            );
            let text = match cause.kind {
                CauseKind::ChangesRequested => "the review on PR #",
                _ => &cause.text,
            };
            assert!(is_about_signals || shown.contains(text), "{text}, {told}");
        }

        let row = row_of(&shown);
        let (first, others) = row.split_once("  or   ").unwrap_or((row, ""));
        let mut before = 0;
        for action in &needs_you.actions {
            let Some((key, opens)) = key_of(action.kind) else {
                let part = if action.goes_on { first } else { others };
                assert!(
                    part.contains(&*one_line(&action.does)),
                    "{action:?}, {told}"
                );
                continue;
            };
            let place = app.hits.button(KeyCode::Char(key));
            assert!(place.is_some(), "{action:?}, {told}");
            let label = format!("{key} ");
            let mut buttons = first.match_indices(&label).map(|(at, _)| at);
            let at = buttons.find(|&at| at == 0 || first[..at].ends_with("  "));
            // Two that have the same key are one button.
            let mut all = needs_you.actions.iter();
            let goes_on =
                all.any(|it| it.goes_on && key_of(it.kind).is_some_and(|(it, _)| it == key));
            assert_eq!(at.is_some(), goes_on, "{action:?}, {told}");
            if let Some(at) = at.filter(|_| action.goes_on) {
                assert!(at >= before, "{action:?}, {told}");
                before = at;
            }
            let mut app = details_of_way(way);
            screen(&mut app, LARGE);
            press(&mut app, KeyCode::Char(key));
            assert_eq!(opened(&app), Some(opens), "{action:?}, {told}");
        }
    }
}

fn failed(id: u64) -> (Task, Results) {
    let overview = task(id, TaskState::Failed, "test: exit code 101", 60);
    let results = checked(results(&overview), "test", 101, OnFail::Fail);
    (overview, results)
}

/// The details of a failed task for which these actions help.
fn with_actions(actions: Vec<Helps>) -> App {
    let (overview, mut results) = failed(1);
    with_needs(&overview, &mut results.details);
    results.details.task.needs_you.as_mut().unwrap().actions = actions;
    details_of(Scheme::Dark, overview, results)
}

fn elsewhere(does: &str, command: Option<&str>) -> Helps {
    Helps {
        kind: ActionKind::CorrectOther,
        does: does.to_owned(),
        command: command.map(str::to_owned),
        goes_on: true,
    }
}

#[test]
fn what_a_person_does_elsewhere_is_a_sentence_with_its_command_and_no_button() {
    let mut app = with_actions(vec![elsewhere("frees\nthe\u{1b}[2J disk", Some("df"))]);
    let shown = screen(&mut app, SIZE);
    assert!(row_of(&shown).starts_with("`df` frees the"), "{shown}");
    assert!(next(&shown).starts_with("`df` frees the"), "{shown}");
    let is_plain = |line: &str| !line.chars().any(controls);
    assert!(shown.lines().all(is_plain), "{shown}");
}

#[test]
fn a_sentence_that_does_not_fit_beside_the_buttons_is_whole_below_them() {
    let long = "frees a place on the disk of the machine that has the worktrees of the task";
    let mut app = with_actions(vec![elsewhere(long, None)]);
    let shown = screen(&mut app, SIZE);
    assert!(!row_of(&shown).contains(long), "{shown}");
    assert!(row_of(&shown).contains("…  or   i Talk"), "{shown}");
    assert_eq!(below(&shown), long);

    // One that fits is said once.
    let mut app = with_actions(vec![elsewhere("frees the disk", None)]);
    let shown = screen(&mut app, SIZE);
    assert!(
        row_of(&shown).starts_with("frees the disk  or   i Talk"),
        "{shown}"
    );
    assert_eq!(below(&shown), "");
}

#[test]
fn without_anything_that_helps_that_is_said_before_what_can_be_done_anyway() {
    let nothing = "Nook does not know what helps";
    let mut app = with_actions(Vec::new());
    let shown = screen(&mut app, SIZE);
    let start = format!("{nothing}  or   i Talk to the agent");
    assert!(row_of(&shown).starts_with(&start), "{shown}");
    assert_eq!(next(&shown), nothing);
}

/// Where the button with `key` was drawn, in the lowest row that has one.
fn button(app: &App, key: char) -> Rect {
    let wanted = Does::Key(KeyCode::Char(key).into());
    let mut places = app.hits.places.iter().rev();
    let place = places.find(|(_, does)| *does == wanted);
    place.unwrap_or_else(|| panic!("no button {key}")).0
}

#[test]
fn the_button_under_the_mouse_says_below_what_it_does() {
    let mut app = six_reasons(Scheme::Dark);
    let left = "4 not looked at yet";
    assert_eq!(below(&screen(&mut app, SIZE)), left);
    let (approve, reject) = (button(&app, 'a'), button(&app, 'r'));
    // The gap between two buttons belongs to neither.
    assert_eq!(reject.x, approve.right() + 2);
    let mut over = |column| {
        mouse(&mut app, MouseEventKind::Moved, (column, approve.y));
        below(&screen(&mut app, SIZE)).to_owned()
    };
    let accepts = over(approve.x);
    assert!(accepts.starts_with(&format!("{left}  ")), "{accepts}");
    assert_eq!(over(approve.right() - 1), accepts);
    assert_eq!(over(approve.right()), left);
    let rejects = over(reject.x);
    assert!(rejects.starts_with(&format!("{left}  ")), "{rejects}");
    assert_ne!(rejects, accepts);
}

#[test]
fn approving_is_never_held_back() {
    let mut app = six_reasons(Scheme::Dark);
    screen(&mut app, SIZE);
    let approve = button(&app, 'a');
    click(&mut app, (approve.x, approve.y));
    assert_eq!(opened(&app), Some(Opens::Dialog(Action::Approve)));
}

/// Which of the buttons with `keys` are filled with a color.
fn filled(app: &mut App, keys: [char; 3]) -> [bool; 3] {
    let buffer = render(app, SIZE.0, SIZE.1);
    let quiet = app.theme.ground(Hue::Surface).bg;
    keys.map(|key| {
        let at = button(app, key);
        Some(buffer[(at.x, at.y)].bg) != quiet
    })
}

#[test]
fn only_the_first_button_is_filled_and_the_approval_once_every_reason_was_seen() {
    let mut app = six_reasons(Scheme::Dark);
    assert_eq!(filled(&mut app, ['a', 'r', 'i']), [false; 3]);
    look_at_all(&mut app, SIZE);
    assert_eq!(filled(&mut app, ['a', 'r', 'i']), [true, false, false]);
    assert_eq!(below(&screen(&mut app, SIZE)), "");

    let (overview, results) = failed(1);
    let mut app = details_of(Scheme::Dark, overview, results);
    assert_eq!(filled(&mut app, ['f', 'i', 'T']), [true, false, false]);
}

#[test]
fn only_a_button_that_goes_on_has_its_name_in_a_color() {
    let mut app = six_reasons(Scheme::Dark);
    let buffer = render(&mut app, SIZE.0, SIZE.1);
    let theme = app.theme;
    let of = |key| {
        let at = button(&app, key);
        let cell = &buffer[(at.x + 3, at.y)];
        (Some(cell.fg), cell.modifier.contains(Modifier::BOLD))
    };
    assert_eq!(of('a'), (theme.fg(Action::Approve.hue()).fg, true));
    assert_eq!(of('r'), (theme.fg(Action::Reject.hue()).fg, true));
    assert_eq!(of('i'), (theme.fg(Hue::Text).fg, false));
}

#[test]
fn below_26_rows_the_keys_of_what_goes_on_begin_the_last_row() {
    for width in [80, 120] {
        let mut app = six_reasons(Scheme::Dark);
        let shown = screen(&mut app, (width, 26));
        assert!(shown.contains("a Approve all 5"), "{shown}");
        let shown = screen(&mut app, (width, 25));
        assert!(!shown.contains("a Approve all 5"), "{shown}");
        let row = row_of(&shown);
        assert!(
            row.starts_with("a approve  r reject   space keys"),
            "{shown}"
        );
        // Only the key and its name can be clicked.
        let reject = button(&app, 'r');
        assert_eq!(reject.width, 8);
        click(&mut app, (reject.right() - 1, reject.y));
        assert_eq!(opened(&app), Some(Opens::Dialog(Action::Reject)));
    }
}

#[test]
fn what_does_not_fit_is_left_out_from_the_end_and_is_in_the_list_behind_space() {
    let mut app = six_reasons(Scheme::Dark);
    let shown = screen(&mut app, (80, 30));
    assert!(row_of(&shown).contains("i Talk to the agent"), "{shown}");
    assert!(!row_of(&shown).contains("GitHub"), "{shown}");
    press(&mut app, KeyCode::Char(' '));
    let list = screen(&mut app, (80, 60));
    assert!(list.contains("GitHub"), "{list}");
}

#[test]
fn at_no_width_a_button_is_cut_or_or_stands_alone() {
    let large = [
        "a Approve all 5",
        "r Reject",
        "i Talk to the agent",
        "O Open on GitHub",
    ];
    let small = ["a approve", "r reject"];
    for width in 24..110 {
        let mut app = six_reasons(Scheme::Dark);
        let shown = screen(&mut app, (width, 30));
        let Some((_, row)) = shown.split_once("  then  ") else {
            continue;
        };
        let row = row.split('┃').next().unwrap().replace("  or   ", "  ");
        let parts = row
            .split("  ")
            .map(str::trim)
            .filter(|part| !part.is_empty());
        for (part, whole) in parts.zip(large) {
            assert_eq!(part, whole, "{width}:\n{shown}");
        }

        let shown = screen(&mut app, (width, 24));
        let row = row_of(&shown);
        for (at, whole) in small.iter().enumerate() {
            let part = row.split("  ").nth(at).unwrap_or_default().trim();
            let is_other = part.is_empty() || part == "space keys";
            assert!(is_other || part == *whole, "{width}:\n{shown}");
        }
    }
}

fn helps(kind: ActionKind, goes_on: bool) -> Helps {
    Helps {
        kind,
        does: format!("does {kind:?}"),
        command: None,
        goes_on,
    }
}

/// The same key is about the gates as soon as the branch has commits that GitHub has not checked.
#[test]
fn the_key_for_the_checks_says_that_it_runs_the_gates_on_new_commits() {
    let of = |overview: Task| {
        let mut results = results(&overview);
        with_needs(&overview, &mut results.details);
        let needs_you = results.details.task.needs_you.as_mut().unwrap();
        needs_you.actions = vec![helps(ActionKind::RerunCi, true)];
        let mut app = details_of(Scheme::Dark, overview, results);
        let line = next(&screen(&mut app, (200, 34))).to_owned();
        press(&mut app, KeyCode::Char('c'));
        (line, opened(&app))
    };
    let overview = with_status(1, cut_off_on_github(1), 60);
    let (line, opens) = of(overview.clone());
    assert_eq!(line, "c does RerunCi");
    assert_eq!(opens, Some(Opens::Dialog(Action::RerunCi)));
    let (line, opens) = of(with_new_commits(overview));
    assert_eq!(line, "c runs the gates on the commits that a person made");
    assert_eq!(opens, Some(Opens::Dialog(Action::Recheck)));
}

#[test]
fn a_drop_and_a_conversation_that_would_be_refused_have_no_button() {
    use ActionKind::{CorrectSettings, Drop, Fix, Resume};
    // Only the agent of a fix is wrong in the settings then.
    let of_the_fix = vec![helps(CorrectSettings, true), helps(Resume, false)];
    for (actions, has_drop, has_talk) in [
        (vec![helps(Fix, true)], false, true),
        (vec![helps(Fix, true), helps(Drop, false)], true, true),
        (vec![helps(CorrectSettings, true)], false, false),
        (of_the_fix, false, true),
    ] {
        let told = format!("{actions:?}");
        let mut app = with_actions(actions);
        screen(&mut app, LARGE);
        let has = |key| app.hits.button(KeyCode::Char(key)).is_some();
        assert_eq!((has('D'), has('i')), (has_drop, has_talk), "{told}");
    }
}

/// An approval says nothing about another cause.
#[test]
fn the_button_to_approve_counts_only_what_is_approved() {
    let (tasks, mut results) = like_the_design();
    let id = results.details.task.id;
    let overview = tasks.into_iter().find(|task| task.id == id).unwrap();
    with_needs(&overview, &mut results.details);
    let needs_you = results.details.task.needs_you.as_mut().unwrap();
    let mut other = needs_you.causes[0].clone();
    other.kind = CauseKind::StartFailed;
    other.look_at.clear();
    needs_you.causes.push(other);
    let overview = Task {
        start_failed: Some(StartFailed {
            why: StartReason::AutoRetry,
            detail: "no room".to_owned(),
        }),
        ..overview
    };
    let mut app = details_of(Scheme::Dark, overview, results);
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("6 reasons"), "{shown}");
    assert!(row_of(&shown).starts_with("a Approve all 5 "), "{shown}");
    assert_eq!(app.reasons(), Some(5));
}

/// No event of the task says that something else holds back what helps, or does not anymore.
#[test]
fn the_details_are_read_again_when_the_project_stops_or_has_no_room() {
    let (overview, results) = failed(1);
    let mut app = details_of(Scheme::Dark, overview, results);
    for (message, is_read_again) in [
        (Response::ProjectStop { stop: None }, true),
        (Response::NoRoom { no_room: None }, true),
        (Response::Pong, false),
    ] {
        let before = app.wanted().unwrap().revision;
        let told = format!("{message:?}");
        from_daemon(&mut app, Update::Message(message));
        let after = app.wanted().unwrap().revision;
        assert_eq!(after != before, is_read_again, "{told}");
    }
}

#[test]
fn a_task_that_went_on_has_nothing_behind_then_until_it_was_read_again() {
    let (overview, results) = failed(1);
    let mut app = details_of(Scheme::Dark, overview.clone(), results);
    let shown = screen(&mut app, SIZE);
    assert!(row_of(&shown).starts_with("f Fix"), "{shown}");

    // Somebody else had it fixed, and it runs again.
    let runs = Task {
        state: TaskState::Running,
        runs: 2,
        ..overview
    };
    put(&mut app, runs);
    let shown = screen(&mut app, SIZE);
    assert!(!shown.contains("  then  "), "{shown}");
    assert_eq!(app.hits.button(KeyCode::Char('f')), None, "{shown}");
    press(&mut app, KeyCode::Char('f'));
    assert_eq!(opened(&app), None);

    // It came back for something else. What helped before is not what goes on now.
    let stopped = Task {
        runs: 2,
        ..at_limit(1, LimitKind::FiveHours, std::time::Duration::from_hours(1))
    };
    put(&mut app, stopped.clone());
    let shown = screen(&mut app, SIZE);
    assert!(!shown.contains("  then  "), "{shown}");
    let mut results = crate::fixtures::results(&stopped);
    results.details.runs = 2;
    give_results(&mut app, results);
    let shown = screen(&mut app, SIZE);
    assert!(row_of(&shown).starts_with("t Resume"), "{shown}");
}
