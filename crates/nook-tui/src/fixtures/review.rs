//! Several issues that get a task each, in the dialog for a new task.

use nook_core::dependency::{Blocker, BlockerStatus};
use nook_core::issue::known::IssueRef;
use nook_core::issue::plan::PlannedIssue;
use nook_core::protocol::Request;
use nook_core::queue::Priority;
use nook_core::scheduler::{Field, Mistake, Needed, PlannedTask, RequestedTask};
use nook_core::task::{Task, TaskId, TaskState};
use ratatui::crossterm::event::{
    Event, KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;

use super::*;
use crate::app::{App, Link};
use crate::theme::Scheme;
use crate::ui::Does;

fn id(number: u64) -> TaskId {
    TaskId::new(number).unwrap()
}

fn blocker(repository: Option<&str>, number: u64, status: BlockerStatus) -> Blocker {
    let repository = repository.map(str::to_owned);
    Blocker {
        issue: IssueRef { repository, number },
        status,
    }
}

/// What GitHub says about the issues `numbers`. The issues 47, 52, and 57 block each other in
/// a row, and so do 60, 61, and 63.
pub(crate) fn planned(numbers: &[u64]) -> Vec<PlannedIssue> {
    let open = |number| blocker(None, number, BlockerStatus::Open);
    let done = BlockerStatus::Completed { base_commit: None };
    let plan = |&number: &u64| PlannedIssue {
        issue: issue(number),
        author: if number == 60 { "stranger" } else { "mika" }.to_owned(),
        is_by_member: number != 60,
        blocked_by: match number {
            52 => vec![open(47)],
            57 => vec![blocker(None, 40, done.clone()), open(52)],
            58 => vec![open(55), blocker(None, 41, BlockerStatus::NotPlanned)],
            60 => vec![blocker(None, 49, BlockerStatus::Task { task: id(2) })],
            61 => vec![open(60)],
            // The same number in another repository is another issue.
            63 => vec![
                open(61),
                blocker(Some("yournook/excel"), 47, BlockerStatus::Open),
            ],
            _ => Vec::new(),
        },
    };
    numbers.iter().map(plan).collect()
}

fn from_issue(task: u64, number: u64) -> Task {
    Task {
        issue: Some(issue(number)),
        ..super::task(task, TaskState::NeedsReview, "why", 60)
    }
}

/// The list of the issues, of which 49 has task 2, after each of the `steps`, each of which
/// is drawn.
fn after_steps(scheme: Scheme, size: (u16, u16), steps: &[&str]) -> App {
    let tasks = vec![
        super::task(1, TaskState::Running, "why", 60),
        from_issue(2, 49),
    ];
    let mut app = app(scheme, tasks);
    render(&mut app, size.0, size.1);
    for keys in ["n", "\u{14}"].iter().chain(steps) {
        app.asks.clear();
        press_keys(&mut app, keys);
        render(&mut app, size.0, size.1);
    }
    app
}

/// The keys that look for each of the issues, mark it, and empty the field again.
fn marks(numbers: &[u64]) -> String {
    let keys = numbers.iter().map(|it| format!("#{it}\u{13}\u{15}"));
    keys.collect()
}

pub(crate) fn review_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let after = |numbers: &[u64], steps: &[&str]| {
        let marks = marks(numbers);
        let all: Vec<&str> = [marks.as_str()].iter().chain(steps).copied().collect();
        after_steps(scheme, size, &all)
    };
    let mut refused = after(&[47, 52], &["\n"]);
    let changed = "the text of issue #52 changed after you read it";
    refuse(&mut refused, &[changed]);
    let mut reading = after(&[47, 52], &[]);
    press(&mut reading, KeyCode::Enter);
    let mut failed = after(&[47, 52], &[]);
    press(&mut failed, KeyCode::Enter);
    let why = "GitHub shows no open issue #52 in yournook/app";
    answers::refuse_last(&mut failed, why);
    vec![
        ("review_marks", after(&[52, 57], &[])),
        ("review", after(&[47, 52, 57, 60], &["\n", "\u{19}p"])),
        ("review_not_marked", after(&[57, 58, 63], &["\n"])),
        (
            "review_many",
            after(
                &[47, 52, 55, 57, 58, 60, 61, 63],
                &["\n", "\u{19}\u{19}\u{19}\u{19}\u{19}\u{19}"],
            ),
        ),
        ("review_refused", refused),
        ("review_reading", reading),
        ("review_failed", failed),
    ]
}

#[test]
fn the_dialog_shows_the_tasks_of_the_marked_issues() {
    crate::golden::golden_screens(&crate::golden::ALL, review_screens);
}

const SIZE: (u16, u16) = (80, 24);

/// The list of the issues with these marked.
fn marked(numbers: &[u64]) -> App {
    after_steps(Scheme::Plain, SIZE, &[&marks(numbers)])
}

/// What a task of each of these issues would be.
fn reviewing(numbers: &[u64]) -> App {
    after_steps(Scheme::Plain, SIZE, &[&marks(numbers), "\n"])
}

fn press(app: &mut App, code: KeyCode) {
    app.event(Event::Key(code.into()));
}

fn screen(app: &mut App) -> String {
    text(&render(app, SIZE.0, SIZE.1))
}

#[track_caller]
fn assert_shows(app: &mut App, expected: &str) {
    let screen = screen(app);
    assert!(screen.contains(expected), "{expected}\n{screen}");
}

/// The same for a sentence that can take several rows of the dialog.
#[track_caller]
fn assert_says(app: &mut App, expected: &str) {
    let screen = screen(app);
    let rows = screen.lines().filter_map(|row| row.split('│').nth(1));
    let words: Vec<&str> = rows.flat_map(str::split_whitespace).collect();
    assert!(words.join(" ").contains(expected), "{expected}\n{screen}");
}

#[track_caller]
fn assert_hides(app: &mut App, unexpected: &str) {
    let screen = screen(app);
    assert!(!screen.contains(unexpected), "{unexpected}\n{screen}");
}

/// The issues that the dialog shows, from above, and the chosen one.
fn shown(app: &mut App) -> (Vec<u64>, Option<u64>) {
    render(app, SIZE.0, SIZE.1);
    let form = app.form.as_ref().unwrap();
    let entries = app.entries(form);
    let chosen = entries.get(form.review.place(&entries));
    let chosen = chosen.map(|entry| entry.from.issue.number);
    let rows = app.hits.seen(|does| match does {
        Does::Planned(number) => Some(*number),
        _ => None,
    });
    (rows.into_iter().map(|(_, number)| number).collect(), chosen)
}

/// Presses `enter`, and returns the tasks that the daemon is asked for.
#[track_caller]
fn confirm(app: &mut App) -> Vec<PlannedTask> {
    render(app, SIZE.0, SIZE.1);
    app.asks.clear();
    press(app, KeyCode::Enter);
    match answers::all(&app.asks).pop() {
        Some((_, Asked::Do(_, _, request))) => match *request {
            Request::RunAll {
                tasks,
                only_check: false,
                ..
            } => tasks,
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}\n{}", screen(app)),
    }
}

/// The issue of each task that the daemon is asked for, and what the task waits for.
#[track_caller]
fn confirm_order(app: &mut App) -> Vec<(u64, Vec<Needed>)> {
    let tasks = confirm(app).into_iter();
    tasks.map(|it| (it.issue.unwrap(), it.after)).collect()
}

fn waits_for(number: u64) -> Vec<Needed> {
    vec![Needed::Name(format!("#{number}"))]
}

/// The daemon answers the tasks that `enter` asks for.
#[track_caller]
fn answer(app: &mut App, response: Response) {
    confirm(app);
    let (form, asked) = answers::asked(app.asks.pop().unwrap());
    let Asked::Do(project, purpose, _) = asked else {
        panic!("{asked:?}");
    };
    app.answered(answers::done(
        form,
        project,
        purpose,
        Ok(Box::new(response)),
    ));
}

/// The daemon creates none of them because of these mistakes.
#[track_caller]
fn refuse(app: &mut App, messages: &[&str]) {
    let mistakes = messages.iter().zip(0..).map(|(message, task)| Mistake {
        task,
        field: Field::Issue,
        message: (*message).to_owned(),
    });
    let mistakes = mistakes.collect();
    answer(app, Response::TasksRefused { mistakes });
}

/// The issues that GitHub was asked about last.
fn asked_about(app: &mut App) -> Option<Vec<u64>> {
    match app.asks.pop().map(answers::asked) {
        Some((_, Asked::Several(numbers))) => Some(numbers),
        _ => None,
    }
}

/// Clicks on the place on the screen that does `does`.
#[track_caller]
fn click(app: &mut App, does: &Does) {
    render(app, SIZE.0, SIZE.1);
    let place = app.hits.places.iter().rev().find(|(_, it)| it == does);
    let area = place.expect("nothing there does that").0;
    mouse(app, MouseEventKind::Down(MouseButton::Left), area);
}

/// Does something at the right end of `area`, where no number can be clicked.
fn mouse(app: &mut App, kind: MouseEventKind, area: Rect) {
    app.event(Event::Mouse(MouseEvent {
        kind,
        column: area.right() - 1,
        row: area.y,
        modifiers: KeyModifiers::NONE,
    }));
}

#[test]
fn three_issues_in_a_row_get_tasks_that_wait_for_each_other() {
    let mut app = reviewing(&[57, 47, 52]);
    assert_eq!(shown(&mut app), (vec![47, 52, 57], Some(47)));
    assert_shows(&mut app, "by mika  waits for #47 ");
    assert_shows(&mut app, "by mika  waits for #52 ");
    assert_shows(&mut app, "create 3");
    // What blocks an issue and is closed is not said, and neither is what is marked.
    for unexpected in ["#40", "not for", "Not marked", "No task waits"] {
        assert_hides(&mut app, unexpected);
    }
    let task = |number, after| PlannedTask {
        name: Some(format!("#{number}")),
        issue: Some(number),
        read: Some(issue(number)),
        after,
        agent: Some("claude".to_owned()),
        ..PlannedTask::default()
    };
    let expected = [
        task(47, Vec::new()),
        task(52, waits_for(47)),
        task(57, waits_for(52)),
    ];
    assert_eq!(confirm(&mut app), expected);
}

#[test]
fn once_the_tasks_are_created_the_first_one_is_chosen_on_the_board() {
    for (count, says) in [
        (3, "Created tasks 5, 6, 7."),
        (1, "Created task 5."),
        (0, "Created tasks ."),
    ] {
        let mut app = reviewing(&[47, 52, 57]);
        let created = |number| RequestedTask {
            task: super::task(number, TaskState::Queued, "why", 0).into(),
            title: String::new(),
            is_issue_closed: false,
        };
        let tasks = (5..5 + count).map(created).collect();
        answer(&mut app, Response::TasksRequested { tasks });
        assert!(app.form.is_none());
        assert_shows(&mut app, says);
        for number in 5..5 + count {
            put(&mut app, super::task(number, TaskState::Queued, "why", 0));
        }
        let chosen = app.spaces.shown().selected;
        assert_eq!(chosen == Some(id(5)), count > 0, "{chosen:?}");
    }
}

#[test]
fn the_marks_stay_while_the_user_searches_and_looks_at_the_other_pages() {
    let mut app = marked(&[57, 52]);
    assert_shows(&mut app, "2 marked");
    press_keys(&mut app, "receipt");
    assert_shows(&mut app, "[ ] #60 ");
    assert_shows(&mut app, "2 marked");
    press_keys(&mut app, "\u{15}rate");
    assert_shows(&mut app, "[x] #52 ");
    // The other tab, and the review.
    press_keys(&mut app, "\u{14}");
    press_keys(&mut app, "\u{14}\u{15}");
    assert_shows(&mut app, "2 marked");
    press_keys(&mut app, "\n");
    assert_shows(&mut app, "New tasks");
    press_keys(&mut app, "\u{14}");
    assert_shows(&mut app, "[x] #57 ");

    // The same key takes a mark away, and without one there is a single task as always.
    press_keys(&mut app, &marks(&[57, 52]));
    assert_shows(&mut app, "↑ ↓  choose");
    press_keys(&mut app, "rate\n");
    assert_shows(&mut app, "New task for issue #52");
}

#[test]
fn a_search_without_a_match_has_nothing_to_mark() {
    let mut app = marked(&[]);
    press_keys(&mut app, "zzz");
    assert_hides(&mut app, "mark several");
    press_keys(&mut app, "\u{13}\u{15}");
    assert_shows(&mut app, "↑ ↓  choose");
}

#[test]
fn an_issue_that_has_a_task_cannot_be_marked_and_the_list_says_why() {
    let mut app = marked(&[]);
    press_keys(&mut app, "#49\u{13}");
    assert_shows(&mut app, "Issue #49 has task 2 already.");
    assert_shows(&mut app, "    #49 ");
    assert_shows(&mut app, "↑ ↓  choose");
    press_keys(&mut app, "\u{15}\u{13}");
    assert_hides(&mut app, "has task 2 already");
    assert_shows(&mut app, "1 marked");

    // With a mark, `enter` is about the marked ones, whichever is chosen.
    press_keys(&mut app, "\u{15}#49");
    assert_shows(&mut app, "enter next");
    let mut app = marked(&[]);
    press_keys(&mut app, "#49");
    assert_shows(&mut app, "enter open its task");
}

#[test]
fn an_issue_that_got_a_task_in_the_meantime_is_left_out_and_the_others_wait_for_that() {
    let mut app = reviewing(&[47, 52, 57]);
    put(&mut app, from_issue(8, 47));
    assert_shows(&mut app, "#47 has task 8 already, so it is left out.");
    assert_shows(&mut app, "by mika  waits for task 8 ");
    assert_shows(&mut app, "create 2");
    let expected = [(52, vec![Needed::Task(id(8))]), (57, waits_for(52))];
    assert_eq!(confirm_order(&mut app), expected);

    // Its mark can still be taken away in the list, but not come back.
    let mut app = marked(&[47, 52]);
    put(&mut app, from_issue(8, 47));
    press_keys(&mut app, &marks(&[47]));
    assert_shows(&mut app, "1 marked");
    press_keys(&mut app, &marks(&[47]));
    assert_shows(&mut app, "1 marked");

    // Nothing is left to be created.
    let mut app = reviewing(&[47]);
    put(&mut app, from_issue(8, 47));
    assert_shows(&mut app, "Nothing to create.");
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.asks.len(), 0);
    assert_shows(&mut app, "Each of these issues has a task already.");
}

#[test]
fn a_blocker_that_is_not_marked_is_named_and_a_adds_it() {
    let mut app = reviewing(&[57]);
    assert_shows(&mut app, "by mika  not for #52 (open) ");
    assert_shows(&mut app, "Not marked, but blocks a task: #52 (open).");
    assert_eq!(confirm_order(&mut app), [(57, Vec::new())]);

    let mut app = reviewing(&[57]);
    app.asks.clear();
    press(&mut app, KeyCode::Char('a'));
    // The same key does not ask twice, and nothing is created before the answer.
    press_keys(&mut app, "apx\n\n");
    assert_eq!(app.asks.len(), 0);
    // The new one is blocked, too.
    assert_eq!(shown(&mut app).0, [52, 57]);
    assert_shows(&mut app, "Not marked, but blocks a task: #47 (open).");
    press_keys(&mut app, "a");
    assert_hides(&mut app, "Not marked");
    let expected = [(47, Vec::new()), (52, waits_for(47)), (57, waits_for(52))];
    assert_eq!(confirm_order(&mut app), expected);
}

#[test]
fn a_blocker_that_no_task_can_be_made_of_is_named_but_not_offered() {
    let mut app = reviewing(&[60, 61, 63]);
    assert_shows(&mut app, "No task waits for yournook/excel#47 (open).");
    assert_hides(&mut app, "Not marked");
    assert_hides(&mut app, "a add");
    app.asks.clear();
    press(&mut app, KeyCode::Char('a'));
    assert_eq!(app.asks.len(), 0);

    // Another issue of the same number does not stand for it, and each is named once.
    let mut app = reviewing(&[47, 55, 58, 63]);
    let same = "No task waits for #41 (closed as not planned), yournook/excel#47 (open).";
    assert_says(&mut app, same);
    let order = confirm_order(&mut app);
    assert_eq!(order[2], (58, waits_for(55)));
    assert_eq!(order[3], (63, Vec::new()));
}

#[test]
fn a_blocker_of_two_issues_is_named_once() {
    let mut app = marked(&[55, 61]);
    press(&mut app, KeyCode::Enter);
    let mut issues = planned(&[55, 61]);
    issues[0].blocked_by = issues[1].blocked_by.clone();
    give(&mut app, issues);
    assert_shows(&mut app, "blocks a task: #60 (open). No task");
}

/// GitHub answers the last question about the marked issues with `issues`.
fn give(app: &mut App, issues: Vec<PlannedIssue>) {
    let (form, _) = answers::asked(app.asks.pop().unwrap());
    app.answered(answers::issues_planned(form, Ok(issues)));
}

#[test]
fn issues_that_block_each_other_are_shown_and_left_to_the_daemon() {
    let mut app = marked(&[47, 52, 55]);
    press(&mut app, KeyCode::Enter);
    let mut issues = planned(&[47, 52, 55]);
    issues[0].blocked_by = vec![blocker(None, 52, BlockerStatus::Open)];
    give(&mut app, issues);
    assert_eq!(shown(&mut app).0, [55, 47, 52]);
    let circle = "the tasks would wait for each other: \"#47\" needs \"#52\" needs \"#47\"";
    refuse(&mut app, &[circle]);
    assert_shows(&mut app, "No task was created: the tasks would wait");
}

#[test]
fn an_error_creates_nothing_and_the_dialog_stays_with_the_issues_read_again() {
    let mut app = reviewing(&[47, 52]);
    press_keys(&mut app, "p");
    let changed = "the text of issue #47 changed after you read it";
    let agent = "there is no agent \"claude\"";
    refuse(&mut app, &[changed, agent, agent]);
    let says = format!("No task was created: {changed}; {agent}.");
    assert_says(&mut app, &says);
    assert_shows(&mut app, "Asking GitHub…");
    // Nothing is sent before the new text can be read.
    let asked = app.asks.len();
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.asks.len(), asked);

    let mut again = planned(&[47, 52]);
    again[0].issue.body = "Another text".to_owned();
    give(&mut app, again);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.asks.len(), 0);
    assert_shows(&mut app, "GitHub has just answered. Look at it first.");
    let tasks = confirm(&mut app);
    assert_eq!(tasks[0].read.as_ref().unwrap().body, "Another text");
    assert_eq!(tasks[0].priority, Priority::Urgent);

    // An error that is not about one of the tasks.
    answers::refuse_last(&mut app, "the daemon stopped");
    assert_shows(&mut app, "the daemon stopped");
    assert_eq!(asked_about(&mut app), Some(vec![47, 52]));
}

#[test]
fn a_dialog_that_was_closed_too_early_says_below_that_nothing_was_created() {
    let mut app = reviewing(&[47]);
    confirm(&mut app);
    assert_shows(&mut app, "Asking the daemon…");
    let (form, asked) = answers::asked(app.asks.pop().unwrap());
    let Asked::Do(project, purpose, _) = asked else {
        panic!("{asked:?}");
    };
    press(&mut app, KeyCode::Esc);
    let mistakes = vec![Mistake {
        task: 0,
        field: Field::Issue,
        message: "it is closed".to_owned(),
    }];
    let refused = Ok(Box::new(Response::TasksRefused { mistakes }));
    app.answered(answers::done(form, project, purpose, refused));
    assert_shows(&mut app, "No task was created: it is closed.");
}

#[test]
fn what_github_does_not_say_is_asked_again_with_enter() {
    let mut app = marked(&[47, 52]);
    press(&mut app, KeyCode::Enter);
    assert_shows(&mut app, "Asking GitHub…");
    assert_hides(&mut app, "Nothing to create.");
    answers::refuse_last(&mut app, "no login");
    assert_shows(&mut app, "No login");
    assert_shows(&mut app, "try again");
    press(&mut app, KeyCode::Enter);
    assert_eq!(asked_about(&mut app), Some(vec![47, 52]));

    // Another version of the daemon is not asked at all.
    let mut app = marked(&[47]);
    app.spaces.shown_mut().link = Link::OtherVersion;
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.asks.len(), 0);
    assert_shows(&mut app, "The daemon runs another version of nook.");
}

#[test]
fn the_priority_decides_the_order_also_of_what_an_urgent_task_needs() {
    let mut app = reviewing(&[55, 60, 61, 63]);
    assert_eq!(shown(&mut app), (vec![55, 60, 61, 63], Some(55)));
    press_keys(&mut app, "\u{19}\u{19}\u{19}\u{19}p");
    assert_eq!(shown(&mut app), (vec![60, 61, 63, 55], Some(63)));
    let tasks = confirm(&mut app);
    let priorities: Vec<Priority> = tasks.iter().map(|task| task.priority).collect();
    let normal = Priority::Normal;
    assert_eq!(priorities, [normal, normal, Priority::Urgent, normal]);

    // Low, and then normal again.
    let mut app = reviewing(&[55, 61]);
    press_keys(&mut app, "pp");
    assert_eq!(shown(&mut app), (vec![61, 55], Some(55)));
    assert_eq!(confirm(&mut app)[1].priority, Priority::Low);
    let mut app = reviewing(&[55, 61]);
    press_keys(&mut app, "ppp");
    assert_eq!(shown(&mut app), (vec![55, 61], Some(55)));
}

#[test]
fn x_takes_an_issue_out_and_the_last_one_leads_back_to_the_list() {
    let mut app = reviewing(&[47, 52, 57]);
    press_keys(&mut app, "\u{19}x");
    assert_eq!(shown(&mut app), (vec![47, 57], Some(57)));
    // It is a blocker that is not marked now.
    assert_shows(&mut app, "Not marked, but blocks a task: #52 (open).");
    press_keys(&mut app, "x");
    assert_eq!(shown(&mut app), (vec![47], Some(47)));
    assert_eq!(confirm_order(&mut app), [(47, Vec::new())]);

    let mut app = reviewing(&[47, 52]);
    press_keys(&mut app, "xx");
    assert_shows(&mut app, "[ ] #47 ");
    assert_shows(&mut app, "↑ ↓  choose");
}

#[test]
fn the_agent_is_chosen_for_all() {
    let mut app = reviewing(&[47, 52]);
    press(&mut app, KeyCode::Right);
    let agents = confirm(&mut app).into_iter().map(|task| task.agent);
    let agents: Vec<_> = agents.collect();
    assert_eq!(agents, [Some("codex".to_owned()), Some("codex".to_owned())]);
}

#[test]
fn the_author_of_each_issue_is_shown_and_o_opens_its_text() {
    let mut app = reviewing(&[47, 52, 60]);
    let stranger = "    by stranger, not a member  waits for task 2 ";
    assert_shows(&mut app, stranger);
    assert_eq!(screen(&mut app).matches("not a member").count(), 1);
    press_keys(&mut app, "\u{19}o");
    assert_shows(&mut app, "─ issue #52 ─");
    assert_shows(&mut app, "Limit the attempts per email address.");
    press(&mut app, KeyCode::Esc);
    assert_shows(&mut app, "New tasks");
    assert_eq!(shown(&mut app).1, Some(52));
}

#[test]
fn the_mouse_marks_and_chooses_and_a_click_outside_keeps_the_marks() {
    let mut app = marked(&[]);
    click(&mut app, &Does::Mark(57));
    assert_shows(&mut app, "[x] #57 ");
    // With a mark, a click on a row marks that one, too. It is the row of #61.
    click(&mut app, &Does::Pick(1));
    assert_shows(&mut app, "[x] #61 ");
    assert_shows(&mut app, "2 marked");
    let outside = Rect::new(0, 0, 1, 1);
    let down = MouseEventKind::Down(MouseButton::Left);
    mouse(&mut app, down, outside);
    assert_shows(&mut app, "Still open, to keep what you wrote.");

    let mut app = reviewing(&[47, 52, 57]);
    click(&mut app, &Does::Planned(57));
    assert_eq!(shown(&mut app).1, Some(57));
    let over = Rect::new(40, 12, 1, 1);
    mouse(&mut app, MouseEventKind::ScrollUp, over);
    assert_eq!(shown(&mut app).1, Some(52));
    press(&mut app, KeyCode::Up);
    press(&mut app, KeyCode::Up);
    assert_eq!(shown(&mut app).1, Some(47));
    mouse(&mut app, MouseEventKind::ScrollDown, over);
    assert_eq!(shown(&mut app).1, Some(52));
}

#[test]
fn the_chosen_task_is_in_view_however_many_there_are() {
    let all = [47, 52, 55, 57, 58, 60, 61, 63];
    let mut app = reviewing(&all);
    assert_shows(&mut app, "↑ 0  ↓ 2 more");
    let mut last = 0;
    for expected in all {
        let (rows, chosen) = shown(&mut app);
        assert_eq!(chosen, Some(expected));
        assert!(rows.contains(&expected), "{rows:?}");
        last = rows.len();
        press(&mut app, KeyCode::Down);
    }
    assert_shows(&mut app, &format!("↑ {}  ↓ 0 more", all.len() - last));
    // Back at the first ones, the list moves only as far as it has to.
    press(&mut app, KeyCode::Up);
    assert_shows(&mut app, &format!("↑ {}  ↓ 0 more", all.len() - last));
    let mut app = reviewing(&[47, 52]);
    assert_hides(&mut app, "more  ");
}

#[test]
fn a_screen_with_too_little_room_has_no_dialog_and_creates_nothing() {
    for (size, has_room) in [((16, 4), true), ((15, 4), false), ((16, 3), false)] {
        let mut app = marked(&[47]);
        press(&mut app, KeyCode::Enter);
        give(&mut app, planned(&[47]));
        render(&mut app, size.0, size.1);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.asks.len(), usize::from(has_room), "{size:?}");
    }

    // The agents are not drawn over what is above or below them.
    let mut app = reviewing(&[47]);
    for (height, has_row) in [(4, false), (6, true)] {
        let screen = text(&render(&mut app, 80, height));
        assert_eq!(screen.contains(" codex "), has_row, "{screen}");
    }
}
