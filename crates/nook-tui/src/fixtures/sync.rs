//! The sync with the issues of GitHub: at the top of the board, on the cards, and in the
//! dialog with the issues that wait for a person.

use nook_core::event::IssueChange;
use nook_core::issue::Issue;
use nook_core::issue::agreement::{Agreement, AgreementPlan};
use nook_core::issue::known::{IssueRef, IssueSync, KnownIssueState, LeftOut};
use nook_core::protocol::Request;
use nook_core::subscription::LiveTasks;
use nook_core::ui_settings::KeyAction;
use ratatui::buffer::Cell;
use ratatui::crossterm::event::{KeyEvent, KeyModifiers, MouseEventKind};

use super::*;
use crate::app::Bottom;
use crate::asker::{Answer, Ask, Got, Then, Want};
use crate::relations::Relations;

const WIDE: (u16, u16) = (120, 34);
const NARROW: (u16, u16) = (80, 24);

/// Tells the app how far the issues of the shown project are read.
pub(crate) fn tell_sync(app: &mut App, issues: Option<IssueSync>) {
    from_daemon(app, Update::Message(Response::IssueSync { issues }));
}

fn left_out(number: u64, title: &str, needs_agreement: bool) -> LeftOut {
    let why = if needs_agreement {
        format!(
            "mallory, who wrote it, is no member of the repository; read it and agree to it \
             with `nook issue agree {number}`"
        )
    } else {
        "it would wait for itself: #7 needs #9 needs #7".to_owned()
    };
    LeftOut {
        number,
        title: title.to_owned(),
        reason: why,
        needs_agreement,
    }
}

fn sync(left_out: Vec<LeftOut>, circles: &[&str]) -> IssueSync {
    IssueSync {
        repository: Some("yournook/app".to_owned()),
        label: "nook".to_owned(),
        last_read: Some(now() - Duration::from_secs(40)),
        problem: None,
        no_tasks: None,
        left_out,
        circles: circles.iter().map(|&circle| circle.to_owned()).collect(),
    }
}

/// The issues were read, and none gets a task because of `why`.
fn no_tasks(why: &str) -> IssueSync {
    IssueSync {
        no_tasks: Some(why.to_owned()),
        ..sync(vec![], &[])
    }
}

/// Two issues and a circle wait for a person. The issue in the circle is not counted again.
pub(crate) fn sync_of_three() -> IssueSync {
    let issues = vec![
        left_out(53, "Let me log in with my phone number", true),
        left_out(58, "The sidebar jumps when a message arrives", true),
        left_out(7, "Show the invoices", false),
    ];
    sync(issues, &["#7 needs #9 needs #7"])
}

const TEXT: &str = "I lost my password, and have no email address.\n\n\
                    Send a code to the phone number of the account.\n\
                    It should end after 10 minutes.";

fn theirs(body: &str) -> Issue {
    Issue {
        number: 53,
        url: "https://github.com/yournook/app/issues/53".to_owned(),
        title: "Let me log in with my phone number".to_owned(),
        body: body.to_owned(),
    }
}

pub(crate) fn plan_of(body: &str, agreement: Agreement) -> AgreementPlan {
    AgreementPlan {
        issue: theirs(body),
        author: "mallory".to_owned(),
        agreement,
        agreed_before: None,
    }
}

/// The text of [`TEXT`], to which the user agreed when it said something else.
fn changed_plan() -> AgreementPlan {
    let before = TEXT.replace("10 minutes", "a day");
    AgreementPlan {
        agreed_before: Some(theirs(&before)),
        ..plan_of(TEXT, Agreement::Outdated)
    }
}

/// The board of the design, where Nook made two of the tasks because of a label and the
/// issue of one was closed since.
pub(crate) fn synced(scheme: Scheme, size: (u16, u16)) -> App {
    let mut tasks = like_the_design().0;
    for id in [12, 18] {
        by_id(&mut tasks, id).by_label = true;
    }
    by_id(&mut tasks, 18).issue_change = IssueChange {
        state: KnownIssueState::Closed,
        has_new_text: true,
        ..IssueChange::default()
    };
    let mut app = app(scheme, tasks);
    tell_sync(&mut app, Some(sync_of_three()));
    render(&mut app, size.0, size.1);
    app
}

/// The only thing that the app asks the daemon for.
#[track_caller]
fn asked(app: &mut App) -> (Request, Then) {
    assert_eq!(app.asks.len(), 1, "{:?}", app.asks);
    let Ask { want, then } = app.asks.remove(0);
    let Want::Daemon(request) = want else {
        panic!("the daemon was not asked");
    };
    (*request, then)
}

fn respond(app: &mut App, then: Then, got: Result<Response, &str>) {
    let got = got.map(Got::Response).map_err(str::to_owned);
    app.answered(Answer { then, got });
}

/// Answers what was asked for with this plan.
#[track_caller]
pub(crate) fn give_plan(app: &mut App, plan: AgreementPlan) {
    let (request, then) = asked(app);
    assert!(matches!(request, Request::PlanAgreement { .. }));
    respond(app, then, Ok(Response::AgreementPlan(Box::new(plan))));
}

/// The dialog with the text of `plan`, as it was just drawn.
fn reading(plan: AgreementPlan, size: (u16, u16)) -> App {
    with_plan(Scheme::Plain, size, plan)
}

/// The list of what waits.
pub(crate) fn sync_list(scheme: Scheme, size: (u16, u16)) -> App {
    let mut app = synced(scheme, size);
    type_keys(&mut app, "A");
    app
}

/// The text of an issue that waits.
pub(crate) fn sync_text(scheme: Scheme, size: (u16, u16)) -> App {
    with_plan(scheme, size, plan_of(TEXT, Agreement::Missing))
}

fn with_plan(scheme: Scheme, size: (u16, u16), plan: AgreementPlan) -> App {
    let mut app = sync_list(scheme, size);
    type_keys(&mut app, "\n");
    give_plan(&mut app, plan);
    render(&mut app, size.0, size.1);
    app
}

pub(crate) fn sync_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let mut problem = synced(scheme, size);
    let no_answer = IssueSync {
        problem: Some("gh: could not resolve host".to_owned()),
        ..sync(vec![], &[])
    };
    tell_sync(&mut problem, Some(no_answer));
    let mut failed = sync_text(scheme, size);
    type_keys(&mut failed, "a");
    let (_, then) = asked(&mut failed);
    respond(&mut failed, then, Err("the disk is full"));
    vec![
        ("sync-board", synced(scheme, size)),
        ("sync-problem", problem),
        ("sync-list", sync_list(scheme, size)),
        ("sync-text", sync_text(scheme, size)),
        ("sync-changed", with_plan(scheme, size, changed_plan())),
        ("sync-failed", failed),
    ]
}

#[test]
fn the_board_the_list_and_the_text_look_as_they_are_drawn_here() {
    crate::golden::golden_screens(&crate::golden::ALL, sync_screens);
}

/// Tells how far the issues of the project with the space `number` are read, of which `waiting`
/// wait for a person.
fn tell_waiting(app: &mut App, number: u64, waiting: Option<u64>) {
    let waiting = waiting.map(|count| (1..=count).map(|at| left_out(52 + at, "A", true)));
    let issues = waiting.map(|waiting| sync(waiting.collect(), &[]));
    app.daemon(number, Update::Message(Response::IssueSync { issues }));
}

/// The board of the group with `app`, `api`, and `web`, whose issues Nook does not read, or in
/// which so many wait.
fn group_with(all: [Option<u64>; 3]) -> App {
    let mut app = all_in_shop(&[("app", vec![]), ("api", vec![]), ("web", vec![])]);
    for (number, waiting) in (1..).zip(all) {
        tell_waiting(&mut app, number, waiting);
    }
    app
}

#[test]
fn the_board_of_a_group_says_first_in_which_project_an_issue_waits() {
    for (all, api_fails, says) in [
        (
            [Some(0), Some(0), Some(1)],
            true,
            "? 1 issue waits for you in web · all read 40s ago",
        ),
        (
            [Some(1), Some(0), Some(1)],
            true,
            "? 1 issue waits for you in app · all read 40s ago",
        ),
        (
            [Some(0), Some(0), None],
            true,
            "! issues in api last read 40s ago: no gh",
        ),
        (
            [None, Some(0), Some(0)],
            false,
            "issues in api read 40s ago",
        ),
        (
            [None, None, Some(3)],
            false,
            "? 3 issues wait for you in web",
        ),
    ] {
        let mut app = group_with(all);
        if api_fails {
            let issues = Some(IssueSync {
                problem: Some("no gh".to_owned()),
                ..sync(vec![], &[])
            });
            app.daemon(2, Update::Message(Response::IssueSync { issues }));
        }
        let shown = screen(&mut app, WIDE);
        assert!(shown.contains(says), "no {says:?} in\n{shown}");
    }
    let mut app = group_with([Some(0), Some(0), None]);
    let issues = Some(no_tasks("Git is too old"));
    app.daemon(2, Update::Message(Response::IssueSync { issues }));
    let shown = screen(&mut app, WIDE);
    let says = "! issues in api read 40s ago, but none gets a task: Git is too old";
    assert!(shown.contains(says), "{shown}");
    let shown = screen(&mut group_with([None, None, None]), WIDE);
    assert!(!shown.contains("S read now"), "{shown}");
}

#[test]
fn the_keys_of_the_issues_are_for_the_project_that_the_board_of_a_group_names() {
    let mut app = group_with([Some(0), None, Some(1)]);
    type_keys(&mut app, "S");
    let project = name("web");
    assert_eq!(asked(&mut app).0, Request::SyncIssues { project });

    type_keys(&mut app, "A");
    let shown = screen(&mut app, WIDE);
    assert!(shown.contains("waits for you on GitHub · web"), "{shown}");
    // It stays with its project, also if another one has more to say meanwhile.
    tell_waiting(&mut app, 1, Some(1));
    tell_waiting(&mut app, 3, Some(0));
    assert_eq!(app.space_with_issues().project, name("web"));
    tell_waiting(&mut app, 3, Some(1));
    type_keys(&mut app, "\n");
    let expected = Request::PlanAgreement {
        project: name("web"),
        number: 53,
    };
    assert_eq!(asked(&mut app).0, expected);
    let shown = screen(&mut app, WIDE);
    assert!(shown.contains("issue #53 · web"), "{shown}");
}

/// The second row of the board of no task, where `issues` are read so far.
fn second_row(issues: IssueSync, width: u16) -> String {
    let mut app = app(Scheme::Plain, vec![]);
    tell_sync(&mut app, Some(issues));
    let screen = screen(&mut app, (width, 24));
    screen.lines().nth(1).unwrap().trim().to_owned()
}

#[test]
fn the_board_says_when_the_issues_were_read_or_why_not_and_how_many_wait() {
    let one = || vec![left_out(53, "A", true)];
    let quiet = |last_read, problem: Option<&str>| IssueSync {
        last_read,
        problem: problem.map(str::to_owned),
        ..sync(vec![], &[])
    };
    let read = sync(vec![], &[]).last_read;
    for (issues, says) in [
        (quiet(read, None), "issues read 40s ago"),
        (quiet(None, None), "issues not read yet"),
        (quiet(None, Some("no gh")), "! issues not read: no gh"),
        (
            quiet(read, Some("no\ngh")),
            "! issues last read 40s ago: no gh",
        ),
        (
            no_tasks("old\nGit"),
            "! issues read 40s ago, but none gets a task: old Git",
        ),
        (
            IssueSync {
                problem: Some("no gh".to_owned()),
                ..no_tasks("old Git")
            },
            "! issues last read 40s ago: no gh",
        ),
        (
            sync(one(), &[]),
            "? 1 issue waits for you · all read 40s ago",
        ),
        (
            sync(vec![], &["#1 needs #1"]),
            "? 1 issue waits for you · all read 40s ago",
        ),
        (
            sync_of_three(),
            "? 3 issues wait for you · all read 40s ago",
        ),
        // What waits without a person is not counted.
        (
            sync(vec![left_out(7, "A", false)], &[]),
            "issues read 40s ago",
        ),
    ] {
        let row = second_row(issues, 80);
        let (said, keys) = row.split_once("   ").unwrap();
        assert_eq!(said, says);
        let has_look = says.starts_with('?');
        let expected = if has_look {
            "A look   S read now"
        } else {
            "S read now"
        };
        assert_eq!(keys.trim(), expected);
    }
}

#[test]
fn the_keys_go_before_what_waits_is_cut() {
    // The text has 23 columns, the keys with the cell between them have 22, and one cell is
    // before the keys and at each side of the row.
    let waits = "? 3 issues wait for you";
    let at = |width| second_row(sync_of_three(), width);
    let all = at(48);
    assert!(
        all.starts_with(waits) && all.ends_with("S read now"),
        "{all}"
    );
    let few = at(47);
    assert!(few.starts_with(waits) && !few.contains("read now"), "{few}");
}

#[test]
fn nothing_is_said_while_the_setting_is_off_and_a_lost_connection_matters_more() {
    for size in [WIDE, NARROW] {
        let tasks = like_the_design().0;
        let mut app = app(Scheme::Plain, tasks);
        let before = screen(&mut app, size);
        tell_sync(&mut app, None);
        assert_eq!(screen(&mut app, size), before);
        tell_sync(&mut app, Some(sync_of_three()));
        let with_line = screen(&mut app, size);
        assert!(with_line.contains("3 issues wait for you"), "{with_line}");
        // The list begins below the line, and nothing of it is covered.
        assert!(with_line.contains("Needs you"), "{with_line}");
        from_daemon(&mut app, Update::Lost("gone".to_owned()));
        let lost = screen(&mut app, size);
        assert!(lost.contains("Connection lost"), "{lost}");
        assert!(!lost.contains("wait for you"), "{lost}");

        let mut app = synced(Scheme::Plain, size);
        tell_sync(&mut app, None);
        assert!(!screen(&mut app, size).contains("wait for you"));
        for key in ["A", "S"] {
            type_keys(&mut app, key);
            let said = screen(&mut app, size);
            assert!(said.contains("does not read the issues"), "{said}");
            assert!(app.agree.is_none() && app.asks.is_empty());
        }
    }
}

#[test]
fn the_line_has_keys_only_where_they_work() {
    for (keys, has_keys) in [
        ("", true),
        ("\n", false),
        ("v", false),
        ("\u{10}", false),
        ("/", false),
    ] {
        let mut app = synced(Scheme::Plain, WIDE);
        type_keys(&mut app, keys);
        let shown = screen(&mut app, WIDE);
        assert!(shown.contains("3 issues wait for you"), "{keys}: {shown}");
        assert_eq!(shown.contains("S read now"), has_keys, "{keys}: {shown}");
    }
}

#[test]
fn s_reads_the_issues_now_and_says_what_came_of_it() {
    let task = || task(1, TaskState::Queued, "why", 1).into();
    let failed = IssueSync {
        problem: Some("no\nanswer".to_owned()),
        ..sync(vec![], &[])
    };
    let good = || sync(vec![], &[]);
    let wrong = |why: &str| Bottom::Wrong(format!("The issues were not read: {why}"));
    let done = |tasks: &str| Bottom::done(format!("Read the issues. {tasks}"));
    let synced_with = |issues, tasks| Ok(Response::IssuesSynced { issues, tasks });
    for (got, says) in [
        (synced_with(good(), vec![]), done("No task changed.")),
        (synced_with(good(), vec![task()]), done("1 task changed.")),
        (
            synced_with(good(), vec![task(), task()]),
            done("2 tasks changed."),
        ),
        // They were read, and a task can have changed.
        (
            synced_with(no_tasks("old\nGit"), vec![task()]),
            Bottom::Wrong(
                "Read the issues. 1 task changed. No issue gets a task: old Git".to_owned(),
            ),
        ),
        (synced_with(failed, vec![]), wrong("no answer")),
        (Err("no daemon"), wrong("no daemon")),
    ] {
        // From the board, and from the list of what waits.
        for keys in ["S", "AS"] {
            let mut app = synced(Scheme::Plain, NARROW);
            type_keys(&mut app, keys);
            assert!(screen(&mut app, NARROW).contains("Reading the issues…"));
            let (request, then) = asked(&mut app);
            let project = app.spaces.shown().project.clone();
            assert_eq!(request, Request::SyncIssues { project });
            respond(&mut app, then, got.clone());
            assert_eq!(app.bottom, says);
        }
    }
}

/// The row of the list that is chosen, or nothing if the list is not open.
fn chosen(app: &mut App) -> String {
    let screen = screen(app, NARROW);
    let rows = screen.lines().filter_map(|row| row.split_once("│▌"));
    let row = rows.map(|(_, row)| row).next();
    // Blanks fill the rest of the row, and the board is at the right of the dialog.
    let row = row.unwrap_or_default().split("  ").next();
    row.unwrap().to_owned()
}

#[test]
fn the_list_has_each_issue_and_each_circle_and_says_why_they_wait() {
    let mut app = synced(Scheme::Plain, NARROW);
    type_keys(&mut app, "A");
    let first = "#53 Let me log in with my phone number";
    let circle = "? in a circle: #7 needs #9 needs #7";
    assert_eq!(chosen(&mut app), first);
    let shown = screen(&mut app, NARROW);
    let why = "mallory, who wrote it, is no member of the repository ";
    assert!(
        shown.contains(why) && !shown.contains("nook issue"),
        "{shown}"
    );
    for (keys, row) in [
        ("j", "#58 The sidebar jumps when a message arrives"),
        ("jj", circle),
        ("k", "#58 The sidebar jumps when a message arrives"),
        ("g", first),
        ("G", circle),
    ] {
        type_keys(&mut app, keys);
        assert_eq!(chosen(&mut app), row, "{keys}");
    }
    // A circle has no text to agree to.
    let shown = screen(&mut app, NARROW);
    assert!(shown.contains("Remove one of these blockers"), "{shown}");
    assert!(!shown.contains("read it"), "{shown}");
    type_keys(&mut app, "\n");
    assert!(app.asks.is_empty());

    for (code, row) in [
        (KeyCode::Home, first),
        (
            KeyCode::Down,
            "#58 The sidebar jumps when a message arrives",
        ),
        (KeyCode::Up, first),
        (KeyCode::End, circle),
    ] {
        press(&mut app, code);
        assert_eq!(chosen(&mut app), row, "{code:?}");
    }
    // The chosen one can be gone by the next time.
    tell_sync(&mut app, Some(sync(vec![left_out(53, "Mine", true)], &[])));
    assert_eq!(chosen(&mut app), "#53 Mine");
    tell_sync(&mut app, Some(sync(vec![], &[])));
    assert!(screen(&mut app, NARROW).contains("No issue waits for you."));
    type_keys(&mut app, "\n");
    assert!(app.asks.is_empty());
}

#[test]
fn a_long_list_scrolls_and_says_where_it_is() {
    let many = (1..=20).map(|number| left_out(number, "Some issue", true));
    let mut app = synced(Scheme::Plain, NARROW);
    tell_sync(&mut app, Some(sync(many.collect(), &[])));
    type_keys(&mut app, "A");
    let shown = screen(&mut app, NARROW);
    assert!(shown.contains(" 1 of 20 "), "{shown}");
    // 14 rows are left on 24.
    assert!(shown.contains("#14 Some") && !shown.contains("#15 Some"));
    type_keys(&mut app, "G");
    let shown = screen(&mut app, NARROW);
    assert!(shown.contains(" 20 of 20 "), "{shown}");
    assert!(shown.contains("#7 Some") && !shown.contains("#6 Some"));

    // One that fits says nothing.
    let some = (1..=14).map(|number| left_out(number, "Some issue", true));
    tell_sync(&mut app, Some(sync(some.collect(), &[])));
    let shown = screen(&mut app, NARROW);
    assert!(!shown.contains(" of 14 "), "{shown}");
}

#[test]
fn an_issue_shows_its_author_and_its_whole_text_and_agreeing_sends_that_text() {
    let mut app = synced(Scheme::Plain, NARROW);
    type_keys(&mut app, "A\n");
    let shown = screen(&mut app, NARROW);
    assert!(shown.contains("Reading it on GitHub"), "{shown}");
    assert!(!shown.contains("a agree"), "{shown}");
    // Nothing can be agreed to before it is there.
    type_keys(&mut app, "aO");
    let (request, then) = asked(&mut app);
    let project = app.spaces.shown().project.clone();
    let expected = Request::PlanAgreement {
        project: project.clone(),
        number: 53,
    };
    assert_eq!(request, expected);
    let plan = plan_of(TEXT, Agreement::Missing);
    respond(&mut app, then, Ok(Response::AgreementPlan(Box::new(plan))));

    // It is there, but nobody saw it yet.
    type_keys(&mut app, "a");
    assert!(app.asks.is_empty());

    let shown = screen(&mut app, NARROW);
    for says in [
        "issue #53",
        "mallory wrote it, and is no member of the repository.",
        "An agent would do what this text says, on your computer.",
        "│ Let me log in with my phone number",
        "│ Send a code to the phone number of the account.",
        "│ It should end after 10 minutes.",
        "https://github.com/yournook/app/issues/53",
        "a agree",
        "esc leave it out",
    ] {
        assert!(shown.contains(says), "no {says:?} on:\n{shown}");
    }
    assert!(!shown.contains("It changed"), "{shown}");
    type_keys(&mut app, "aa");
    let (request, then) = asked(&mut app);
    let expected = Request::AgreeToIssue {
        project,
        issue: theirs(TEXT),
    };
    assert_eq!(request, expected);

    respond(&mut app, then, Ok(Response::AgreementRecorded));
    let said = "Agreed to the text of issue #53. Its task follows.";
    assert_eq!(app.bottom, Bottom::done(said));
    // Others wait, so their list is there again.
    assert!(chosen(&mut app).starts_with("#53"));
}

#[test]
fn the_dialog_closes_after_the_last_one() {
    let mut app = synced(Scheme::Plain, NARROW);
    tell_sync(&mut app, Some(sync(vec![left_out(53, "Mine", true)], &[])));
    type_keys(&mut app, "A\n");
    give_plan(&mut app, plan_of(TEXT, Agreement::Missing));
    screen(&mut app, NARROW);
    type_keys(&mut app, "a");
    let (_, then) = asked(&mut app);
    respond(&mut app, then, Ok(Response::AgreementRecorded));
    assert!(app.agree.is_none());
}

/// Protects `docs/security-model.md#what-nook-protects`,
/// "The issue of somebody else needs your agreement, which covers one text."
#[test]
fn a_long_text_can_be_agreed_to_only_after_its_end_was_on_the_screen() {
    let long = (1..=50).map(|line| format!("line {line}."));
    let long = long.collect::<Vec<_>>().join("\n");
    let mut app = reading(plan_of(&long, Agreement::Missing), NARROW);
    let last = |app: &mut App| screen(app, NARROW).contains("line 50.");
    assert!(!last(&mut app));
    type_keys(&mut app, "a");
    assert!(app.asks.is_empty());
    let says = "Read it to its end first. G goes there.";
    assert_eq!(app.bottom, Bottom::Wrong(says.to_owned()));

    // The key alone is not enough: the end has to be drawn.
    type_keys(&mut app, "Ga");
    assert!(app.asks.is_empty());
    assert!(last(&mut app));
    // It was seen, also if the user goes back.
    type_keys(&mut app, "g");
    assert!(!last(&mut app));
    type_keys(&mut app, "a");
    assert!(matches!(asked(&mut app).0, Request::AgreeToIssue { .. }));

    // A window without room for a row shows nothing of it.
    let mut app = synced(Scheme::Plain, NARROW);
    type_keys(&mut app, "A\n");
    give_plan(&mut app, plan_of("", Agreement::Missing));
    for size in [(80, 10), (8, 24), (1, 1), (4, 3)] {
        render(&mut app, size.0, size.1);
        type_keys(&mut app, "Ga");
        assert!(app.asks.is_empty(), "{size:?}");
    }
}

#[test]
fn an_agreement_that_failed_says_why_and_can_be_tried_again() {
    let mut app = reading(plan_of(TEXT, Agreement::Missing), NARROW);
    type_keys(&mut app, "a");
    let (_, then) = asked(&mut app);
    respond(&mut app, then, Err("no\ndaemon"));
    let shown = screen(&mut app, NARROW);
    assert!(shown.contains("No daemon"), "{shown}");
    assert!(shown.contains("It should end after 10 minutes."), "{shown}");
    type_keys(&mut app, "a");
    assert!(!screen(&mut app, NARROW).contains("No daemon"));
    let (request, then) = asked(&mut app);
    assert!(matches!(request, Request::AgreeToIssue { .. }));

    // After the dialog was closed, the board says it.
    type_keys(&mut app, "\u{1b}\u{1b}");
    assert!(app.agree.is_none());
    respond(&mut app, then.clone(), Err("no daemon"));
    let says = "Issue #53 was not agreed to: no daemon";
    assert_eq!(app.bottom, Bottom::Wrong(says.to_owned()));
    type_keys(&mut app, "A\n");
    asked(&mut app);
    respond(&mut app, then, Ok(Response::AgreementRecorded));
    assert!(matches!(app.bottom, Bottom::Done { .. }));
    let is_open = { app.agree.as_ref() }.is_some_and(|dialog| dialog.open.is_some());
    assert!(is_open, "the answer is about another dialog");
}

/// The cell where `words` begin on the screen of 80 columns.
fn cell_of(app: &mut App, words: &str) -> Cell {
    let drawn = render(app, NARROW.0, NARROW.1);
    let rows = text(&drawn);
    let mut rows = (0..).zip(rows.lines());
    let (row, line) = rows.find(|(_, line)| line.contains(words)).unwrap();
    let (before, _) = line.split_once(words).unwrap();
    let column = u16::try_from(before.chars().count()).unwrap();
    drawn[(column, row)].clone()
}

#[test]
fn the_button_to_agree_stands_out_only_while_it_does_something() {
    let mut app = sync_text(Scheme::Dark, NARROW);
    let button = |app: &mut App| cell_of(app, "a agree").bg;
    let stands_out = button(&mut app);
    type_keys(&mut app, "a");
    let (_, then) = asked(&mut app);
    assert_ne!(button(&mut app), stands_out);
    respond(&mut app, then, Err("no daemon"));
    assert_eq!(button(&mut app), stands_out);
}

#[test]
fn the_dialog_has_another_color_if_there_is_nothing_to_agree_to() {
    let title = |agreement| {
        let mut app = with_plan(Scheme::Dark, NARROW, plan_of(TEXT, agreement));
        cell_of(&mut app, "issue #53").fg
    };
    let waits = title(Agreement::Missing);
    assert_eq!(title(Agreement::Outdated), waits);
    assert_ne!(title(Agreement::NotNeeded), waits);
    assert_eq!(title(Agreement::Given), title(Agreement::NotNeeded));
}

#[test]
fn a_text_that_could_not_be_read_says_why_and_enter_tries_again() {
    let mut app = synced(Scheme::Plain, NARROW);
    type_keys(&mut app, "A\n");
    let (first, then) = asked(&mut app);
    // While it is read, `enter` does not ask again.
    type_keys(&mut app, "\n");
    assert!(app.asks.is_empty());
    respond(&mut app, then, Err("no answer\u{1b}[2J"));
    let shown = screen(&mut app, NARROW);
    assert!(shown.contains("No answer"), "{shown}");
    assert!(shown.contains("enter try again"), "{shown}");
    type_keys(&mut app, "a");
    assert!(app.asks.is_empty());
    type_keys(&mut app, "\n");
    assert_eq!(app.asks.len(), 1);
    let (again, then) = asked(&mut app);
    assert_eq!(first, again);
    // An answer of another kind is an error too.
    respond(&mut app, then, Ok(Response::AgreementRecorded));
    assert!(screen(&mut app, NARROW).contains("enter try again"));
}

#[test]
fn an_answer_about_another_issue_is_never_taken_for_the_one_on_the_screen() {
    let mut app = synced(Scheme::Plain, NARROW);
    type_keys(&mut app, "A\n");
    let (_, late) = asked(&mut app);
    type_keys(&mut app, "\u{1b}j\n");
    let (request, then) = asked(&mut app);
    assert!(matches!(request, Request::PlanAgreement { number: 58, .. }));
    let plan = |body| Response::AgreementPlan(Box::new(plan_of(body, Agreement::Missing)));
    respond(&mut app, late.clone(), Ok(plan("The late one.")));
    let shown = screen(&mut app, NARROW);
    assert!(shown.contains("Reading it on GitHub"), "{shown}");
    respond(&mut app, then, Ok(plan("The right one.")));
    respond(&mut app, late.clone(), Ok(plan("The late one.")));
    assert!(screen(&mut app, NARROW).contains("The right one."));

    type_keys(&mut app, "\u{1b}\u{1b}");
    respond(&mut app, late, Ok(plan("The late one.")));
    assert!(app.agree.is_none());
}

#[test]
fn a_text_that_changed_since_the_agreement_shows_what_changed_and_then_all_of_it() {
    let mut app = reading(changed_plan(), WIDE);
    let shown = screen(&mut app, WIDE);
    let at = |says: &str| {
        let row = shown.lines().position(|row| row.contains(says));
        row.unwrap_or_else(|| panic!("no {says:?} on:\n{shown}"))
    };
    let rows = [
        at("It changed since you agreed to it:"),
        at("- It should end after a day."),
        at("+ It should end after 10 minutes."),
        at("The whole text now:"),
        at("│ Let me log in with my phone number"),
        at("│ It should end after 10 minutes."),
    ];
    assert!(rows.is_sorted(), "{rows:?}\n{shown}");
    // What stayed is only in the whole text.
    assert_eq!(shown.matches("I lost my password").count(), 1);
    assert_eq!(shown.matches("Send a code").count(), 1);
    type_keys(&mut app, "a");
    let (Request::AgreeToIssue { issue, .. }, _) = asked(&mut app) else {
        panic!("something else was asked");
    };
    assert_eq!(issue, theirs(TEXT));

    // What a terminal does not show is a change too.
    let hidden = AgreementPlan {
        agreed_before: Some(theirs("Do it.")),
        ..plan_of("Do\u{200b} it.", Agreement::Outdated)
    };
    let shown = screen(&mut reading(hidden, WIDE), WIDE);
    assert!(shown.contains("+ Do\\u{200b} it."), "{shown}");
    let blanks = AgreementPlan {
        agreed_before: Some(theirs("Do it.")),
        ..plan_of("Do it.\n\n", Agreement::Outdated)
    };
    let shown = screen(&mut reading(blanks, WIDE), WIDE);
    assert!(shown.contains("Only blanks at its start"), "{shown}");
}

#[test]
fn a_text_that_needs_no_agreement_says_so_and_cannot_be_agreed_to() {
    for (agreement, says) in [
        (Agreement::Given, "You have agreed to this text already."),
        (Agreement::NotNeeded, "Nobody has to agree to it."),
    ] {
        let mut app = reading(plan_of(TEXT, agreement), NARROW);
        let shown = screen(&mut app, NARROW);
        assert!(shown.contains(says), "{shown}");
        let is_member = shown.contains("mallory wrote it, and is a member");
        assert_eq!(is_member, agreement == Agreement::NotNeeded, "{shown}");
        assert!(shown.contains("esc back"), "{shown}");
        assert!(!shown.contains("a agree"), "{shown}");
        type_keys(&mut app, "a");
        assert!(app.asks.is_empty());
    }
}

#[test]
fn what_is_in_an_issue_cannot_control_the_terminal() {
    let evil = "evil\u{1b}[2J\u{202e}\r\u{7}end";
    let mut app = synced(Scheme::Plain, WIDE);
    let mut issues = sync(vec![left_out(53, evil, true)], &[evil]);
    issues.left_out[0].reason = evil.to_owned();
    issues.problem = Some(evil.to_owned());
    tell_sync(&mut app, Some(issues));
    let check = |app: &mut App| {
        let buffer = render(app, WIDE.0, WIDE.1);
        assert!(text(&buffer).contains("evil"));
        for cell in buffer.content() {
            assert!(!cell.symbol().chars().any(controls), "{cell:?}");
        }
    };
    check(&mut app);
    type_keys(&mut app, "A");
    check(&mut app);
    type_keys(&mut app, "\n");
    let issue = Issue {
        title: evil.to_owned(),
        url: format!("https://github.com/{evil}"),
        ..theirs(&format!("{evil}\n{evil}"))
    };
    let plan = AgreementPlan {
        agreed_before: Some(theirs(evil)),
        author: evil.to_owned(),
        issue,
        agreement: Agreement::Outdated,
    };
    give_plan(&mut app, plan);
    check(&mut app);
    // The agent reads them, so they are written out.
    let shown = screen(&mut app, WIDE);
    assert!(shown.contains("\\u{202e}"), "{shown}");
}

#[test]
fn every_way_out_goes_back_one_step_and_other_keys_do_nothing() {
    for back in ["\u{1b}", "q"] {
        let mut app = reading(plan_of(TEXT, Agreement::Missing), NARROW);
        type_keys(&mut app, back);
        assert!(chosen(&mut app).starts_with("#53"), "{back}");
        type_keys(&mut app, back);
        assert!(app.agree.is_none() && !app.leave, "{back}");
        assert!(app.asks.is_empty());
    }
    let mut app = synced(Scheme::Plain, NARROW);
    type_keys(&mut app, "AA");
    assert!(app.agree.is_none());

    // `esc` first takes back the question whether to leave.
    type_keys(&mut app, "A");
    app.event(Event::Key(control('c')));
    type_keys(&mut app, "\u{1b}");
    assert!(app.agree.is_some());
    type_keys(&mut app, "й");
    let says = "The keys are English letters. Switch the input to English.";
    assert_eq!(app.bottom, Bottom::Wrong(says.to_owned()));
    for key in [
        control('j'),
        control('d'),
        KeyEvent::new(KeyCode::Char('q'), KeyModifiers::ALT),
        KeyCode::Char('n').into(),
    ] {
        app.event(Event::Key(key));
        assert!(chosen(&mut app).starts_with("#53"), "{key:?}");
    }
    assert!(app.form.is_none());
    app.leave_the_board();
    assert!(app.agree.is_none());
}

#[test]
fn esc_takes_back_the_question_whether_to_leave_and_closes_the_list_of_keys() {
    let mut app = synced(Scheme::Plain, NARROW);
    type_keys(&mut app, " ");
    app.event(Event::Key(control('c')));
    assert!(app.menu.is_some() && matches!(app.bottom, Bottom::Leave(_)));
    type_keys(&mut app, "\u{1b}");
    assert!(app.menu.is_none() && !matches!(app.bottom, Bottom::Leave(_)));
}

/// The first row of the text in the dialog.
fn first_row(app: &mut App) -> String {
    let screen = screen(app, NARROW);
    let title = screen.lines().position(|row| row.contains(" issue #53 "));
    let row = screen.lines().nth(title.unwrap() + 1).unwrap();
    let (_, row) = row.split_once("│ ").unwrap();
    let row = row.trim_start_matches("│ ").split("  ").next();
    row.unwrap().to_owned()
}

fn wheel(app: &mut App, kind: MouseEventKind) {
    mouse(app, kind, (40, 10));
}

#[test]
fn a_long_text_scrolls_with_the_keys_and_the_wheel() {
    let long = (1..=50).map(|line| format!("line {line}."));
    let long = long.collect::<Vec<_>>().join("\n");
    let mut app = reading(plan_of(&long, Agreement::Missing), NARROW);
    // Line 1 is the sixth row of 55, and 14 are shown.
    let author = "mallory wrote it, and is no member of the repository.";
    assert_eq!(first_row(&mut app), author);
    for (code, says) in [
        (KeyCode::Char('G'), "line 37."),
        (KeyCode::Char('k'), "line 36."),
        (KeyCode::Char('j'), "line 37."),
        (KeyCode::Char('g'), author),
        (KeyCode::End, "line 37."),
        (KeyCode::Up, "line 36."),
        (KeyCode::Down, "line 37."),
        (KeyCode::Home, author),
    ] {
        press(&mut app, code);
        assert_eq!(first_row(&mut app), says, "{code:?}");
    }
    for (key, says) in [
        ('d', "line 3."),
        ('j', "line 3."),
        ('q', "line 3."),
        ('u', author),
    ] {
        app.event(Event::Key(control(key)));
        assert_eq!(first_row(&mut app), says, "ctrl+{key}");
    }
    // Without `ctrl`, they do nothing.
    type_keys(&mut app, "d");
    assert_eq!(first_row(&mut app), author);
    type_keys(&mut app, "ju");
    assert_ne!(first_row(&mut app), author);
    type_keys(&mut app, "g");
    // Any other key than `esc` takes back the question whether to leave, and still works.
    app.event(Event::Key(control('c')));
    type_keys(&mut app, "G");
    assert_eq!(first_row(&mut app), "line 37.");
    type_keys(&mut app, "g");
    wheel(&mut app, MouseEventKind::ScrollDown);
    let title = "Let me log in with my phone number";
    assert_eq!(first_row(&mut app), title);
    wheel(&mut app, MouseEventKind::ScrollUp);
    assert_eq!(first_row(&mut app), author);

    type_keys(&mut app, "\u{1b}");
    wheel(&mut app, MouseEventKind::ScrollDown);
    assert!(chosen(&mut app).starts_with("#58"));
}

#[test]
fn a_click_opens_an_issue_and_the_page_of_the_text() {
    let mut app = synced(Scheme::Plain, NARROW);
    let click = |app: &mut App, does: &Does| {
        screen(app, NARROW);
        let area = app.hits.place(does).unwrap();
        super::click(app, (area.right() - 1, area.y));
    };
    click(&mut app, &Does::Action(KeyAction::WaitingIssues));
    click(&mut app, &Does::Pick(1));
    let (request, then) = asked(&mut app);
    assert!(matches!(request, Request::PlanAgreement { number: 58, .. }));
    let plan = plan_of(TEXT, Agreement::Missing);
    respond(&mut app, then, Ok(Response::AgreementPlan(Box::new(plan))));
    for way in [Does::Page, Does::Key(KeyCode::Char('O').into())] {
        click(&mut app, &way);
        let Some(Ask {
            want: Want::Open(url),
            ..
        }) = app.asks.pop()
        else {
            panic!("no page was opened");
        };
        assert_eq!(url, theirs("").url);
    }
    click(&mut app, &Does::Close);
    assert!(app.agree.is_none());

    let mut elsewhere = plan_of(TEXT, Agreement::Missing);
    elsewhere.issue.url = "file:///etc/passwd".to_owned();
    let mut app = reading(elsewhere, NARROW);
    type_keys(&mut app, "O");
    assert!(app.asks.is_empty());
    assert!(matches!(&app.bottom, Bottom::Wrong(said) if said.contains("not on GitHub")));
}

#[test]
fn a_card_says_that_nook_made_its_task_and_what_changed_on_github() {
    // The card of task 18 has no room for the word, but what is said below the board has.
    let below = "│ sync #52  Add rate limiting";
    for (size, label) in [
        (WIDE, "12 ─ sync #47 ─"),
        (WIDE, below),
        (NARROW, "18 ─ sync #52 Add"),
    ] {
        let mut app = synced(Scheme::Plain, size);
        let shown = screen(&mut app, size);
        assert!(shown.contains(label), "{shown}");
        assert!(shown.contains("issue: closed"), "{shown}");
    }
    let change = |change: IssueChange| {
        let task = Task {
            issue_change: change,
            ..task(1, TaskState::Running, "why", 1)
        };
        Relations::of(&task, None, &LiveTasks::default()).notes(&task)
    };
    let nothing = IssueChange::default;
    let other = || {
        vec![IssueRef {
            repository: None,
            number: 5,
        }]
    };
    let both = |full: &str, short: &str| Some([full.to_owned(), short.to_owned()]);
    assert_eq!(change(nothing()), None);
    for (state, says) in [
        (KnownIssueState::Closed, "issue: closed"),
        (KnownIssueState::NotPlanned, "issue: not planned"),
        (KnownIssueState::Gone, "issue: gone"),
    ] {
        let changed = IssueChange { state, ..nothing() };
        assert_eq!(change(changed), both(says, says));
    }
    let new = IssueChange {
        new_blockers: other(),
        ..nothing()
    };
    let lost = IssueChange {
        lost_blockers: other(),
        ..nothing()
    };
    for changed in [new, lost] {
        let says = "issue: other blockers";
        assert_eq!(change(changed), both(says, says));
    }
    let several = IssueChange {
        has_new_text: true,
        lost_label: true,
        ..nothing()
    };
    let says = both("issue: new text, no label", "issue: new text");
    assert_eq!(change(several.clone()), says);

    // It matters no more once the task is closed.
    let merged = Task {
        issue_change: several,
        ..task(1, TaskState::Merged, "why", 1)
    };
    let notes = Relations::of(&merged, None, &LiveTasks::default()).notes(&merged);
    assert_eq!(notes, None);
}
