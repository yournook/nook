use std::sync::LazyLock;
use std::time::Instant;

use nook_core::cause::{Action as Helps, CauseKind};
use nook_core::config::OnFail;
use nook_core::event::{Event, PushFailed, RecordedEvent, StartFailed, StateChanged};
use nook_core::next_start::StartReason;
use nook_core::protocol::Response;
use nook_core::pull_request::ReviewVerdict;
use nook_core::task::{Task, TaskId, TaskState};
use nook_core::transition::Trigger;
use nook_core::ui_settings::{InUse, Look};
use nook_core::usage::LimitKind;
use ratatui::crossterm::event::{KeyCode, MouseEventKind};
use ratatui::style::Modifier;

use super::*;
use crate::app::{App, Update};
use crate::fixtures::*;
use crate::form::Purpose;
use crate::keys::{action_with, letter};
use crate::reader::{Read, Results};
use crate::session::What;
use crate::theme::Scheme;
use crate::ui::Does;
use crate::{TICK, patience};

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
    // Nothing was left out on purpose, so what the state allows is there.
    screen(&mut app, LARGE);
    for key in ['f', 't', 'T', 'c', 'D'] {
        let place = app.hits.button(KeyCode::Char(key));
        assert!(place.is_some(), "no button {key}");
    }
}

/// Where the button with `key` was drawn, in the lowest row that has one.
fn button(app: &App, key: char) -> Rect {
    let wanted = Does::Action(action_with(key));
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
        let shown = screen(&mut app, (200, 34));
        assert!(!shown.contains("to do yourself"), "{shown}");
        let line = next(&shown).to_owned();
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
    // GitHub did not check these commits, so its checks are no sentence after the gates either.
    let mut overview = with_new_commits(with_status(1, cut_off_on_github(1), 60));
    overview.state = TaskState::Failed;
    let mut results = results(&overview);
    with_needs(&overview, &mut results.details);
    let needs_you = results.details.task.needs_you.as_mut().unwrap();
    needs_you.actions = vec![
        helps(ActionKind::Recheck, true),
        helps(ActionKind::RerunCi, false),
    ];
    let shown = screen(&mut details_of(Scheme::Dark, overview, results), LARGE);
    assert!(!shown.contains("to do yourself"), "{shown}");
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
    other.detail = Some("no room".to_owned());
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

/// Gives the open details an answer after which these actions help.
fn answer_with(app: &mut App, overview: &Task, actions: Vec<Helps>) {
    let mut results = checked(results(overview), "test", 101, OnFail::Fail);
    with_needs(overview, &mut results.details);
    results.details.task.needs_you.as_mut().unwrap().actions = actions;
    give_results(app, results);
}

#[test]
fn what_then_says_follows_the_tasks_that_this_one_needs() {
    let (overview, _) = failed(5);
    let overview = Task {
        after: vec![TaskId::new(2).unwrap()],
        ..overview
    };
    let mut others = [2, 3, 4].map(|id| task(id, TaskState::Verifying, "checks", 5));
    others[0].after = vec![TaskId::new(4).unwrap()];
    let mut app = app(
        Scheme::Dark,
        [vec![overview.clone()], others.to_vec()].concat(),
    );
    app.spaces.shown_mut().select(overview.id);
    app.open_details();
    app.settle_details();
    let waits = "let task 2 pass, so that this one can get its changes";
    answer_with(&mut app, &overview, vec![elsewhere(waits, None)]);
    assert_eq!(next(&screen(&mut app, SIZE)), waits);

    let passes = |id| {
        let change = StateChanged::new(
            TaskState::Verifying,
            Trigger::ChecksPassed,
            "every gate passed".to_owned(),
        );
        let recorded = RecordedEvent {
            seq: 2,
            task: TaskId::new(id).unwrap(),
            recorded_at: now(),
            event: Event::StateChanged(change.unwrap()),
        };
        Update::Message(Response::Event(Box::new(recorded)))
    };
    let before = app.wanted().unwrap().revision;
    from_daemon(&mut app, passes(3));
    assert_eq!(app.wanted().unwrap().revision, before);
    from_daemon(&mut app, passes(2));
    assert_ne!(app.wanted().unwrap().revision, before);
    answer_with(&mut app, &overview, vec![helps(ActionKind::Fix, true)]);
    assert_eq!(next(&screen(&mut app, SIZE)), "f does Fix");
    // Task 2 needs that one.
    let before = app.wanted().map(|wanted| wanted.revision);
    from_daemon(&mut app, passes(4));
    assert!(app.wanted().is_some());
    assert_ne!(app.wanted().map(|wanted| wanted.revision), before);
}

#[test]
fn settings_are_asked_about_again_every_few_seconds_only_while_they_are_wrong() {
    let wrong = || vec![helps(ActionKind::CorrectSettings, true)];
    let (overview, _) = failed(1);
    let mut app = with_actions(wrong());
    let start = now();
    let asks_at = |app: &mut App, seconds| {
        let before = app.wanted().unwrap().revision;
        render_at(app, start + Duration::from_secs(seconds), SIZE);
        app.wanted().unwrap().revision != before
    };
    assert!(!asks_at(&mut app, 0));
    assert!(!asks_at(&mut app, 2));
    assert!(asks_at(&mut app, 3));
    // It waits for the answer, however long that takes.
    assert!(!asks_at(&mut app, 20));
    answer_with(&mut app, &overview, wrong());
    assert!(!asks_at(&mut app, 21));
    assert!(!asks_at(&mut app, 23));
    assert!(asks_at(&mut app, 24));

    // Somebody corrected them, and no event says so.
    answer_with(&mut app, &overview, vec![helps(ActionKind::Fix, true)]);
    let shown = text(
        render_at(&mut app, start + Duration::from_secs(25), SIZE)
            .backend()
            .buffer(),
    );
    assert!(row_of(&shown).starts_with("f Fix"), "{shown}");
    assert!(!asks_at(&mut app, 60));
    assert!(!asks_at(&mut app, 120));

    // A clock that is set back does not stop it.
    answer_with(&mut app, &overview, wrong());
    assert!(!asks_at(&mut app, 200));
    assert!(asks_at(&mut app, 100));
}

/// The key, its name, what it says, and what it opens are about what the core named first.
#[test]
fn the_key_of_the_gates_and_of_the_checks_is_about_what_the_core_named_first() {
    use ActionKind::{MoreTime, Recheck, RerunCi};
    let overview = Task {
        state: TaskState::Failed,
        reason: "test: ran out of time".to_owned(),
        ..with_status(1, cut_off_on_github(1), 60)
    };
    assert!(Action::RerunCi.is_possible(&overview));
    let of = |kinds: &[ActionKind]| {
        let kinds = kinds.iter().enumerate();
        let actions = kinds.map(|(at, &kind)| helps(kind, at == 0)).collect();
        let mut app = app(Scheme::Dark, vec![overview.clone()]);
        app.open_details();
        app.settle_details();
        answer_with(&mut app, &overview, actions);
        app
    };
    for (kinds, line, large, elsewhere, menu, opens) in [
        (
            &[MoreTime][..],
            "c does MoreTime",
            "c Check again",
            false,
            "run the gates again",
            Action::Recheck,
        ),
        (
            &[Recheck, RerunCi],
            "c does Recheck",
            "c Check again",
            true,
            "run the gates again",
            Action::Recheck,
        ),
        (
            &[RerunCi, Recheck],
            "c does RerunCi, or does Recheck",
            "c Run CI again",
            false,
            "run CI or gates again",
            Action::RerunCi,
        ),
    ] {
        let mut app = of(kinds);
        let shown = screen(&mut app, LARGE);
        assert_eq!(next(&shown), line);
        assert!(row_of(&shown).starts_with(large), "{shown}");
        let by_command = "`:rerun-ci` does RerunCi";
        assert_eq!(row_of(&shown).contains(by_command), elsewhere, "{shown}");
        // A small terminal has no such row, and the list on the left has it there too.
        assert_eq!(shown.contains("to do yourself"), elsewhere, "{shown}");
        press(&mut app, KeyCode::Char(' '));
        let list = screen(&mut app, SIZE);
        assert!(list.contains(menu), "{list}");
        press(&mut app, KeyCode::Char('c'));
        assert_eq!(opened(&app), Some(Opens::Dialog(opens)), "{kinds:?}");
    }
}

/// What the core left out would be refused, so neither the buttons nor the list of keys has it.
#[test]
fn what_the_core_knows_and_does_not_name_is_not_offered() {
    let (overview, _) = failed(1);
    let resumes = "resume the conversation";
    for (named, has_it) in [
        (ActionKind::Resume, true),
        (ActionKind::CorrectOther, false),
    ] {
        let mut app = with_actions(vec![helps(named, true)]);
        assert!(Action::Resume.is_possible(&overview));
        screen(&mut app, LARGE);
        let has = |app: &App, key| app.hits.button(KeyCode::Char(key)).is_some();
        assert_eq!(has(&app, 't'), has_it, "{named:?}");
        assert!(!has(&app, 'T') && !has(&app, 'f') && !has(&app, 'c'));
        press(&mut app, KeyCode::Char(' '));
        let list = screen(&mut app, (120, 60));
        assert_eq!(list.contains(resumes), has_it, "{list}");
        assert!(!list.contains("retry in a new one"), "{list}");
    }

    // The core does not speak of the priority.
    let is_it = |cause: &nook_core::cause::Cause| cause.kind == CauseKind::NotPlanned;
    let mut ways = ways().iter();
    let way = ways.find(|way| way.needs_you().causes.iter().any(is_it));
    let way = way.unwrap();
    let mut actions = way.needs_you().actions.iter();
    assert!(actions.all(|it| it.kind != ActionKind::Change));
    let mut app = details_of_way(way);
    screen(&mut app, LARGE);
    assert!(app.hits.button(KeyCode::Char('C')).is_some());
}

/// The details of a task with a log that is longer than the screen, once it was looked at.
fn with_a_long_log(actions: Vec<Helps>) -> App {
    let (overview, mut results) = failed(1);
    with_needs(&overview, &mut results.details);
    results.details.task.needs_you.as_mut().unwrap().actions = actions;
    let mut app = app(Scheme::Dark, vec![overview]);
    let lines = "a line of the log\n".repeat(200);
    open(&mut app, results, &|_| [lines.clone(), String::new()]);
    app
}

#[test]
fn the_lower_edge_has_no_then_without_what_comes_after_it() {
    for (first, whole) in [
        (helps(ActionKind::Fix, true), "f fix"),
        (elsewhere("frees the disk", None), "frees the disk"),
    ] {
        let mut ends = Vec::new();
        for width in 80..150 {
            let mut app = with_a_long_log(vec![first.clone()]);
            screen(&mut app, (width, 34));
            let shown = screen(&mut app, (width, 34));
            let line = shown.lines().find(|line| line.contains("╰─ all looked at"));
            let line = line.unwrap_or_else(|| panic!("{width}:\n{shown}"));
            let (_, edge) = line.split_once("╰─ all looked at ").unwrap();
            let has_then = edge.contains("then");
            let is_whole = edge.starts_with(&format!(" then  {whole} ─"));
            assert_eq!(has_then, is_whole, "{width}:\n{shown}");
            // Without it, the line of the frame goes on at once.
            assert!(has_then || edge.starts_with('─'), "{width}:\n{shown}");
            ends.push(has_then);
        }
        // The text is narrower where the list is beside it.
        assert!(ends.contains(&true) && ends.contains(&false), "{whole}");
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

#[test]
fn what_only_a_person_can_do_stays_apart_and_a_key_says_the_same_thing_once() {
    let apart = [
        elsewhere("frees the disk", None),
        elsewhere("starts it", None),
    ];
    let shown = screen(&mut with_actions(apart.to_vec()), LARGE);
    assert!(
        row_of(&shown).starts_with("frees the disk   starts it"),
        "{shown}"
    );

    let gates = |does: [&str; 2]| {
        let kinds = [ActionKind::Recheck, ActionKind::MoreTime];
        let both = kinds.into_iter().zip(does).map(|(kind, does)| Helps {
            does: does.to_owned(),
            ..helps(kind, true)
        });
        next(&screen(&mut with_actions(both.collect()), LARGE)).to_owned()
    };
    assert_eq!(gates(["runs them", "runs them"]), "c runs them");
    let both = "c runs them, or gives them time";
    assert_eq!(gates(["runs them", "gives them time"]), both);
}

#[test]
fn what_the_core_does_not_name_says_below_what_it_does() {
    let asks = Task {
        interactive: false,
        ..waits_for_the_user(1)
    };
    // An update failed, and the pull request has what passed before.
    let approved = with_review(github(), "mika", ReviewVerdict::Approved, false);
    let not_updated = Task {
        push_failed: Some(PushFailed {
            commit: "c0de".to_owned(),
            detail: "git merge failed".to_owned(),
            in_update: true,
        }),
        ..with_status(1, approved, 60)
    };
    for (overview, key, does) in [
        (asks, 's', "stops the agent"),
        (not_updated, 'm', "merges the pull request on GitHub"),
    ] {
        let results = results(&overview);
        let mut app = details_of(Scheme::Dark, overview, results);
        screen(&mut app, LARGE);
        let at = button(&app, key);
        mouse(&mut app, MouseEventKind::Moved, (at.x, at.y));
        let shown = screen(&mut app, LARGE);
        assert_eq!(below(&shown), does, "{shown}");
    }
}

/// The first width with room for one more button has room for nothing else.
#[test]
fn what_comes_instead_is_there_as_soon_as_it_fits() {
    let spare = |width| {
        let shown = screen(&mut six_reasons(Scheme::Dark), (width, 30));
        let (_, row) = shown.split_once("  then  ")?;
        let (_, instead) = row.split('┃').next()?.split_once("  or   ")?;
        Some(columns(instead) - columns(instead.trim_end()))
    };
    let first = (60..110).find_map(spare);
    assert_eq!(first, Some(2));
}

#[test]
fn a_window_without_room_for_more_says_how_the_task_is() {
    let shown = screen(&mut six_reasons(Scheme::Dark), (80, 6));
    let mut inside = shown.lines().filter(|line| line.contains('┃'));
    assert!(inside.next_back().unwrap().contains("undecided"), "{shown}");
}

/// The board with a task whose checks were cut off and whose gates failed, before anything is read.
fn both_can_run() -> (App, Task) {
    let overview = Task {
        state: TaskState::Failed,
        reason: "test: ran out of time".to_owned(),
        ..with_status(1, cut_off_on_github(1), 60)
    };
    let mut app = app(Scheme::Dark, vec![overview.clone()]);
    app.settle_details();
    (app, overview)
}

#[test]
fn on_the_board_the_key_of_the_gates_is_about_what_the_core_named_first() {
    use ActionKind::{Recheck, RerunCi};
    for (kinds, name, menu, opens) in [
        (
            [Recheck, RerunCi],
            " c recheck ",
            "run the gates again",
            Action::Recheck,
        ),
        (
            [RerunCi, Recheck],
            " c run CI again ",
            "run CI or gates again",
            Action::RerunCi,
        ),
    ] {
        let (mut app, overview) = both_can_run();
        let kinds = kinds.iter().enumerate();
        let actions = kinds.map(|(at, &kind)| helps(kind, at == 0)).collect();
        answer_with(&mut app, &overview, actions);
        let shown = screen(&mut app, SIZE);
        assert!(shown.lines().last().unwrap().contains(name), "{shown}");
        press(&mut app, KeyCode::Char(' '));
        let list = screen(&mut app, (120, 60));
        assert!(list.contains(menu), "{list}");
        press(&mut app, KeyCode::Char('c'));
        assert_eq!(opened(&app), Some(Opens::Dialog(opens)));
    }
}

/// The last row of the board, and the list of keys behind `space`.
fn row_and_list(app: &mut App) -> [String; 2] {
    let shown = screen(app, (200, 34));
    let row = shown.lines().last().unwrap().to_owned();
    let entries = app.sections().into_iter().flat_map(|it| it.entries);
    let list = entries.map(|it| format!(" {} {}\n", it.label, it.name));
    [row, list.collect()]
}

/// What the daemon could refuse is not offered until it says what helps, and it is again if it
/// cannot say.
#[test]
fn until_the_board_knows_what_helps_it_offers_only_what_is_sure() {
    let (overview, results) = failed(1);
    let mut app = app(Scheme::Dark, vec![overview.clone()]);
    app.settle_details();
    assert!(!app.offers_a_start(&overview));
    for text in row_and_list(&mut app) {
        for key in [" f ", " t ", " T ", " c ", " D "] {
            assert!(!text.contains(key), "{key}: {text}");
        }
    }
    // Nothing is lost for somebody who is faster than the answer.
    let mut fast = app.clone();
    press(&mut fast, KeyCode::Char('f'));
    assert_eq!(opened(&fast), Some(Opens::Dialog(Action::Fix)));

    let mut fails = app.clone();
    let wanted = fails.wanted().unwrap();
    fails.read(Read::Results {
        project: wanted.project,
        task: overview.id,
        revision: wanted.revision,
        results: Err("the disk is full".to_owned()),
    });
    for text in row_and_list(&mut fails) {
        for key in [" f ", " t ", " T ", " c ", " D "] {
            assert!(text.contains(key), "{key}: {text}");
        }
    }

    give_results(&mut app, results);
    let [row, list] = row_and_list(&mut app);
    assert!(row.contains("enter open   f fix   i talk"), "{row}");
    assert!(list.contains(" f let the agent fix it"), "{list}");
}

/// The core has no say in these, and a task that needs nobody waits for no answer.
#[test]
fn what_nobody_refuses_is_offered_at_once() {
    let changes = |overview: &Task| Action::Change.is_possible(overview);
    let mut ways = ways().iter();
    let way = ways.find(|way| changes(&way.task) && !way.task.causes().is_empty());
    let mut stuck = app(Scheme::Dark, vec![way.unwrap().task.clone()]);
    stuck.settle_details();
    let chosen = stuck.spaces.shown().selected_task().unwrap();
    let causes: Vec<_> = chosen.causes().iter().map(|cause| cause.kind).collect();
    for text in row_and_list(&mut stuck) {
        assert!(text.contains(" C "), "{causes:?}: {text}");
        assert!(!text.contains(" D "), "{causes:?}: {text}");
    }

    let mut waits = app(Scheme::Dark, vec![waits_for_the_user(1)]);
    waits.settle_details();
    let [row, _] = row_and_list(&mut waits);
    assert!(row.contains(" i talk… "), "{row}");
    assert!(row.contains(" s stop "), "{row}");

    let mut queued = app(Scheme::Dark, vec![task(1, TaskState::Queued, "", 1)]);
    queued.settle_details();
    let [row, list] = row_and_list(&mut queued);
    assert!(row.contains(" D drop "), "{row}");
    assert!(list.contains(" D cancel\n"), "{list}");
}

#[test]
fn a_conversation_that_would_be_refused_is_not_offered() {
    use ActionKind::{CorrectSettings, Resume};
    for (actions, has_talk) in [
        (vec![helps(CorrectSettings, true)], false),
        (
            vec![helps(CorrectSettings, true), helps(Resume, false)],
            true,
        ),
    ] {
        let (overview, _) = failed(1);
        let mut app = app(Scheme::Dark, vec![overview.clone()]);
        app.settle_details();
        answer_with(&mut app, &overview, actions);
        assert_eq!(app.offers_a_start(&overview), has_talk);
    }
}

/// The conversation before it ended, and the settings were broken since.
#[test]
fn nor_is_it_below_a_conversation_that_ended() {
    use ActionKind::{CorrectSettings, Resume};
    for (actions, has_talk) in [
        (vec![helps(CorrectSettings, true)], false),
        (
            vec![helps(CorrectSettings, true), helps(Resume, false)],
            true,
        ),
    ] {
        let (overview, _) = failed(1);
        let talks = Task {
            interactive: true,
            ..task(1, TaskState::Running, "setup finished", 60)
        };
        let mut app = app(Scheme::Dark, vec![talks]);
        screen(&mut app, SIZE);
        talk_to(&mut app, 1, SIZE, b"ready");
        tell(&mut app, What::Message(Response::Pong));
        put(&mut app, overview.clone());
        answer_with(&mut app, &overview, actions);
        screen(&mut app, SIZE);
        assert!(app.talk.as_ref().is_some_and(|talk| !talk.is_open()));
        let button = app.hits.button(KeyCode::Char('i'));
        assert_eq!(button.is_some(), has_talk);
    }
}

/// What does the same as another key, or nothing now, has no button of its own.
#[test]
fn the_row_of_the_board_has_no_merge_that_waits() {
    let status = with_review(github(), "mika", ReviewVerdict::ChangesRequested, false);
    let overview = with_status(1, status, 60);
    assert!(Action::merge_waits(&overview));
    let results = results(&overview);
    let mut app = app(Scheme::Dark, vec![overview]);
    app.settle_details();
    give_results(&mut app, results);
    screen(&mut app, LARGE);
    assert_eq!(app.hits.button(KeyCode::Char('m')), None);
    assert!(app.hits.button(KeyCode::Char('f')).is_some());
}

#[test]
fn the_board_asks_about_wrong_settings_again_too() {
    let (overview, _) = failed(1);
    let mut app = app(Scheme::Dark, vec![overview.clone()]);
    app.settle_details();
    answer_with(
        &mut app,
        &overview,
        vec![helps(ActionKind::CorrectSettings, true)],
    );
    let before = app.wanted().unwrap().revision;
    let start = now();
    let mut asks_at = |seconds| {
        render_at(&mut app, start + Duration::from_secs(seconds), SIZE);
        app.wanted().unwrap().revision != before
    };
    assert!(!asks_at(0));
    assert!(!asks_at(2));
    assert!(asks_at(3));
}

/// The number alone does not say which task it is: what was read can be of another one.
#[test]
fn what_was_read_is_only_about_its_own_task() {
    let (overview, mut results) = failed(1);
    with_needs(&overview, &mut results.details);
    assert!(results.needs_you(&overview).is_some());
    let (other, _) = failed(2);
    assert!(results.needs_you(&other).is_none());
}

static DEFAULTS: LazyLock<Keys> = LazyLock::new(Keys::default);

/// `then` for `overview` with these steps, of which the first one goes on.
fn made_of<'a>(overview: &'a Task, steps: &[(By, &str)]) -> Then<'a> {
    let steps = steps.iter().enumerate().map(|(at, &(by, does))| Step {
        by,
        goes_on: at == 0,
        does: does.to_owned(),
    });
    Then {
        overview,
        steps: steps.collect(),
        reasons: 1,
        left: 0,
        keys: &DEFAULTS,
    }
}

#[test]
fn only_a_task_with_which_one_can_talk_says_that_talk_goes_back() {
    let overview = task(1, TaskState::NeedsReview, "high risk", 60);
    let approve = (By::Act(Action::Approve), "goes on");
    let both = "approve goes on, talk goes back";
    let page = made_of(&overview, &[approve, (By::Page, "opens it")]).next();
    assert_ne!(page, both);
    assert!(page.ends_with(" goes on"), "{page}");
    let talk = made_of(&overview, &[approve, (By::Talk, "opens it")]).next();
    assert_eq!(talk, both);
}

/// `docs/terminal-ui/keys.md`: an action can have no key.
#[test]
fn what_goes_on_without_a_key_is_said_without_one() {
    let overview = task(1, TaskState::NeedsReview, "high risk", 60);
    let lines = KeyAction::ALL.iter();
    let lines: Vec<_> = lines.map(|it| format!("{} = []", it.verb())).collect();
    let file = Look::Text(format!("[keys.board]\n{}", lines.join("\n")));
    let (settings, _) = InUse::begin(&file, Ok([].into()));
    let approve = (By::Act(Action::Approve), "opens the pull request");
    let then = Then {
        keys: settings.keys(),
        ..made_of(&overview, &[approve])
    };
    let next = then.next();
    assert!(!next.starts_with(' '), "{next:?}");
    assert!(next.ends_with("opens the pull request"), "{next:?}");
}

#[test]
fn a_sentence_has_all_of_the_row_only_if_nothing_comes_after_it() {
    let overview = task(1, TaskState::Error, "no remote", 60);
    let sentence = (By::Hand, "add a remote with git");
    let width = columns("then") + 2 + columns(sentence.1);
    let alone = made_of(&overview, &[sentence]);
    assert!(alone.fits(width));
    assert!(!alone.fits(width - 1));
    assert!(!made_of(&overview, &[sentence, (By::Page, "opens it")]).fits(width));
}

#[test]
fn a_key_after_then_needs_the_room_of_its_letter_and_its_name() {
    let overview = task(1, TaskState::NeedsReview, "high risk", 60);
    let page = made_of(&overview, &[(By::Page, "opens it")]);
    let width = columns("then  O GitHub");
    assert!(page.fits(width));
    assert!(!page.fits(width - 1));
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
    // The board reads it at once.
    press(&mut app, KeyCode::Char('k'));
    app.settle_details();
    render(&mut app, 120, 34);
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

#[test]
fn the_chosen_task_is_read_again_when_something_else_changes_what_helps() {
    let (overview, results) = failed(1);
    let mut app = answered(Scheme::Plain, overview, results);
    render(&mut app, 120, 34);
    let before = app.wanted().unwrap().revision;
    from_daemon(&mut app, Update::Message(Response::Pong));
    assert_eq!(app.wanted().unwrap().revision, before);
    from_daemon(
        &mut app,
        Update::Message(Response::ProjectStop { stop: None }),
    );
    assert_ne!(app.wanted().unwrap().revision, before);
}

/// What a key opens, in words.
fn opens(mut app: App, key: char) -> String {
    press(&mut app, KeyCode::Char(key));
    let form = app.form.as_ref().map(|form| form.purpose);
    let behind = app.spaces.shown().behind_asked.len();
    format!("{form:?} {behind} {}", app.talk.is_some())
}

/// The last row, the list of keys, and the keys themselves say the same as the details.
#[test]
fn every_way_to_a_person_has_the_same_keys_on_the_board_as_in_the_details() {
    for (number, way) in ways().iter().enumerate() {
        let mut details = details_of_way(way);
        render(&mut details, LARGE.0, LARGE.1);
        let mut board = behind_the_details(details_of_way(way));
        let shown = text(&render(&mut board, LARGE.0, LARGE.1));
        let kinds: Vec<_> = way.needs_you().causes.iter().map(|it| it.kind).collect();
        let told = format!("way {number}, {kinds:?}:\n{shown}");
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
