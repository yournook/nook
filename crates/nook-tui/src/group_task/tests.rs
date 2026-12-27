use nook_core::issue::{Issue, OpenIssue, OpenIssues};
use nook_core::protocol::Request;
use nook_core::scheduler::Work;
use nook_core::task::{TaskId, TaskState};
use ratatui::crossterm::event::KeyCode;

use crate::app::App;
use crate::asker::{Ask, Then, Want};
use crate::fixtures::answers::Asked;
use crate::fixtures::*;
use crate::form::{Form, Purpose, Row};
use crate::issues::Way;
use crate::number::Numbered;
use crate::parts::control;
use crate::project_group::Entry;
use crate::theme::Scheme;
use crate::ui::Does;

use TaskState::{NeedsReview, Running};

const SIZE: (u16, u16) = (120, 40);

fn some(numbers: &[u64], state: TaskState) -> Vec<nook_core::task::Task> {
    let make = |&number| task(number, state, "why", 60);
    numbers.iter().map(make).collect()
}

/// The group `shop` with `app`, `api`, and `web`. Task 3 of `api` is chosen on its board.
fn shop() -> App {
    let mut app = all_in_shop(&[
        ("app", some(&[1, 3], NeedsReview)),
        ("api", some(&[3], NeedsReview)),
        ("web", some(&[7], Running)),
    ]);
    app.give_the_board_the_keys();
    app.choose(card_in(&app, "api", 3));
    app.asks.clear();
    app
}

fn form(app: &App) -> &Form {
    app.form.as_ref().expect("a dialog is open")
}

fn goes_to(app: &App) -> &str {
    app.spaces.shown().project.as_str()
}

/// Presses tab once, which gives the keys to the project of the new task.
fn to_project(app: &mut App) {
    press(app, KeyCode::Tab);
    assert_eq!(form(app).row, Some(Row::Project));
}

/// Answers which agents there are.
fn give_agents(app: &mut App, agents: &[&str]) {
    let asks = std::mem::take(&mut app.asks);
    let mut asked = asks.into_iter().map(answers::asked).rev();
    let last = asked.find(|(_, asked)| *asked == Asked::Agents);
    let (form, _) = last.expect("the agents were not asked for");
    let agents = agents.iter().map(|&name| name.to_owned()).collect();
    app.answered(answers::agents(form, Ok(agents)));
}

/// The projects whose issues were asked for, each with the dialog that asked.
fn asked_for_issues(app: &mut App) -> Vec<(String, u64)> {
    let asks = std::mem::take(&mut app.asks);
    let asked = asks.into_iter().filter_map(|ask| match ask {
        Ask {
            want: Want::Daemon(request),
            then: Then::Issues { form },
        } => match *request {
            Request::ListIssues { project } => Some((project.to_string(), form)),
            other => panic!("{other:?}"),
        },
        _ => None,
    });
    asked.collect()
}

fn listing(number: u64, title: &str) -> OpenIssues {
    OpenIssues {
        issues: vec![OpenIssue {
            issue: Issue {
                number,
                url: format!("https://github.com/yournook/app/issues/{number}"),
                title: title.to_owned(),
                body: String::new(),
            },
            labels: Vec::new(),
        }],
        has_more: false,
    }
}

#[test]
fn a_new_task_says_its_project_and_goes_to_the_one_that_is_chosen() {
    let mut app = shop();
    type_keys(&mut app, "nFix it");
    let first = screen(&mut app, SIZE);
    assert!(first.contains("New task · api"), "{first}");
    to_project(&mut app);
    assert!(screen(&mut app, SIZE).contains("← → another project"));

    // They go round, in the order of the list.
    for (key, project) in [
        (KeyCode::Right, "web"),
        (KeyCode::Right, "app"),
        (KeyCode::Right, "api"),
        (KeyCode::Left, "app"),
        (KeyCode::Left, "web"),
    ] {
        press(&mut app, key);
        assert_eq!(goes_to(&app), project);
        assert_eq!(form(&app).row, Some(Row::Project));
        let shown = screen(&mut app, SIZE);
        assert!(shown.contains(&format!("New task · {project}")), "{shown}");
    }
    app.asks.clear();
    press(&mut app, KeyCode::Enter);

    let asked = app.asks.pop().map(answers::asked).unwrap().1;
    let Asked::Do(project, Purpose::New, request) = asked else {
        panic!("{asked:?}");
    };
    assert_eq!(project, name("web"));
    let Request::Run(task) = *request else {
        panic!("{request:?}");
    };
    assert_eq!(task.project, name("web"));
    assert_eq!(task.work, Work::Prompt("Fix it".to_owned()));
}

#[test]
fn a_new_task_from_the_list_of_the_closed_tasks_goes_to_the_chosen_project_too() {
    let mut app = all_in_shop(&[
        ("api", some(&[3], TaskState::Dropped)),
        ("web", some(&[7], Running)),
    ]);
    type_keys(&mut app, "vnFix it");
    to_project(&mut app);
    press(&mut app, KeyCode::Right);
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("New task · web"), "{shown}");
    assert_eq!(goes_to(&app), "web");
}

#[test]
fn a_click_on_a_project_chooses_it() {
    let mut app = shop();
    type_keys(&mut app, "n");
    screen(&mut app, SIZE);
    let web = card_in(&app, "web", 7).space;
    let at = app.hits.place(&Does::InProject(web)).unwrap();
    click(&mut app, (at.x, at.y));
    assert_eq!(goes_to(&app), "web");
    assert_eq!(form(&app).row, Some(Row::Project));
}

#[test]
fn a_dialog_for_one_project_has_no_row_for_it() {
    let mut app = grouped(Scheme::Plain);
    type_keys(&mut app, "n");
    assert!(!form(&app).rows().contains(&Row::Project));
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains(" New task ─"), "{shown}");
}

#[test]
fn another_project_has_other_agents_and_other_tasks_to_wait_for() {
    let mut app = shop();
    type_keys(&mut app, "nFix it");
    give_agents(&mut app, &["claude", "codex"]);
    app.form.as_mut().unwrap().schedule.after.insert(id(3));
    let before = form(&app).number;
    to_project(&mut app);
    press(&mut app, KeyCode::Right);

    assert!(form(&app).schedule.after.is_empty());
    assert!(form(&app).agents.is_none());
    assert_eq!(form(&app).text.text(), "Fix it");
    // What comes late for the project before is not taken for this one.
    app.answered(answers::agents(before, Ok(vec!["claude".to_owned()])));
    assert!(form(&app).agents.is_none());
    give_agents(&mut app, &["aider"]);
    assert_eq!(form(&app).agent(None), Some("aider"));
}

/// The dialog for a new task of `web`, after the user marked `codex` for one of `api`.
fn marked_codex() -> App {
    let mut app = shop();
    type_keys(&mut app, "nFix it");
    give_agents(&mut app, &["claude", "codex"]);
    to_project(&mut app);
    for key in [KeyCode::Tab, KeyCode::Right, KeyCode::BackTab] {
        press(&mut app, key);
    }
    assert_eq!(form(&app).agent(None), Some("codex"));
    press(&mut app, KeyCode::Right);
    assert_eq!(goes_to(&app), "web");
    app
}

/// What [`started_with`] returns for a request that names no agent.
const NONE_NAMED: &str = "none named";

/// Presses enter. Returns the agent of the task that this asks for, if it asks for one.
fn started_with(app: &mut App) -> Option<String> {
    press(app, KeyCode::Enter);
    let asked = app.asks.iter().map(|ask| answers::of(ask).1);
    let mut agents = asked.filter_map(|asked| match asked {
        Asked::Do(_, _, request) => match *request {
            Request::Run(task) => Some(task.agent),
            Request::RunAll { tasks, .. } => Some(tasks[0].agent.clone()),
            other => panic!("{other:?}"),
        },
        _ => None,
    });
    let agent = agents.next()?;
    Some(agent.unwrap_or_else(|| NONE_NAMED.to_owned()))
}

fn says(app: &App) -> String {
    app.said_in(form(app)).unwrap_or_default()
}

#[test]
fn no_task_starts_before_it_is_known_that_the_project_has_the_marked_agent() {
    let mut app = marked_codex();
    assert_eq!(started_with(&mut app), None);
    let reads = "The agents of web are still being read, so it is not known whether codex is \
                 one of them.";
    assert_eq!(says(&app), reads);
    screen(&mut app, SIZE);
    assert_eq!(
        started_with(&mut app),
        None,
        "having seen it changes nothing"
    );

    give_agents(&mut app, &["claude", "codex"]);
    assert_eq!(says(&app), "", "they were read");
    assert_eq!(started_with(&mut app), Some("codex".to_owned()));
}

#[test]
fn another_error_stays_when_the_agents_come() {
    let mut app = marked_codex();
    app.form.as_mut().unwrap().error = Some("The prompt is empty.".to_owned());
    give_agents(&mut app, &["claude", "codex"]);
    assert_eq!(says(&app), "The prompt is empty.");
}

#[test]
fn an_agent_that_takes_the_place_of_the_marked_one_is_shown_before_a_task_starts() {
    let mut app = marked_codex();
    give_agents(&mut app, &["claude", "aider"]);
    let instead = "web has no agent codex. claude is taken instead.";
    // This key was pressed before the user could see it.
    assert_eq!(started_with(&mut app), None);
    assert_eq!(says(&app), instead);
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains(instead), "{shown}");
    // It stays while the user goes on writing.
    type_keys(&mut app, "\t\t");
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains(instead), "{shown}");
    assert_eq!(started_with(&mut app), Some("claude".to_owned()));
}

#[test]
fn what_is_said_about_the_agent_is_not_seen_while_the_issues_or_the_tasks_are_shown() {
    let mut app = marked_codex();
    give_agents(&mut app, &["claude"]);
    press(&mut app, control('t'));
    screen(&mut app, SIZE);
    press(&mut app, control('t'));
    assert_eq!(started_with(&mut app), None);

    let mut app = marked_codex();
    give_agents(&mut app, &["claude"]);
    app.form.as_mut().unwrap().schedule.open_list();
    screen(&mut app, SIZE);
    app.form.as_mut().unwrap().leave_list();
    assert_eq!(started_with(&mut app), None);

    // Another window can be over the dialog.
    let mut app = marked_codex();
    give_agents(&mut app, &["claude"]);
    app.show_number(Numbered::Listed(issue(52)));
    screen(&mut app, SIZE);
    press(&mut app, KeyCode::Esc);
    assert_eq!(started_with(&mut app), None);

    // Without room for the dialog, nothing is seen either.
    let mut app = marked_codex();
    give_agents(&mut app, &["claude"]);
    screen(&mut app, (8, 3));
    assert_eq!(started_with(&mut app), None);
}

#[test]
fn a_project_without_an_agent_says_that_it_has_not_the_marked_one() {
    let mut app = marked_codex();
    give_agents(&mut app, &[]);
    assert_eq!(says(&app), "web has no agent codex.");
}

#[test]
fn agents_that_could_not_be_read_are_read_again_and_nothing_starts() {
    let mut app = marked_codex();
    for _ in 0..2 {
        let asks = std::mem::take(&mut app.asks);
        let mut asked = asks.into_iter().map(answers::asked).rev();
        let last = asked.find(|(_, asked)| *asked == Asked::Agents);
        let (number, _) = last.expect("the agents were not asked for");
        app.answered(answers::agents(number, Err("no nook.toml".to_owned())));
        assert_eq!(
            says(&app),
            "The agents of web could not be read, so it is not known whether codex is one of \
             them. enter reads them again."
        );
        screen(&mut app, SIZE);
        assert_eq!(started_with(&mut app), None);
        assert!(says(&app).contains("still being read"), "{}", says(&app));
    }
    give_agents(&mut app, &["codex"]);
    assert_eq!(started_with(&mut app), Some("codex".to_owned()));
}

#[test]
fn without_a_marked_agent_a_task_starts_with_the_first_one_of_its_project() {
    let mut app = shop();
    type_keys(&mut app, "nFix it");
    give_agents(&mut app, &["claude", "codex"]);
    to_project(&mut app);
    press(&mut app, KeyCode::Right);
    assert_eq!(
        started_with(&mut app),
        Some(NONE_NAMED.to_owned()),
        "the daemon takes it"
    );

    // Nothing is marked that the project could lack.
    let mut app = shop();
    type_keys(&mut app, "nFix it");
    let number = form(&app).number;
    app.answered(answers::agents(number, Err("no nook.toml".to_owned())));
    assert_eq!(started_with(&mut app), Some(NONE_NAMED.to_owned()));
}

#[test]
fn the_marked_agent_is_marked_again_in_the_project_that_has_it() {
    let mut app = marked_codex();
    give_agents(&mut app, &["claude"]);
    assert_eq!(form(&app).agent(None), Some("claude"));
    press(&mut app, KeyCode::Left);
    give_agents(&mut app, &["claude", "codex"]);
    assert_eq!(form(&app).agent(None), Some("codex"));
    assert_eq!(says(&app), "");
}

#[test]
fn the_tasks_to_wait_for_come_back_with_their_project() {
    let mut app = shop();
    type_keys(&mut app, "n");
    app.form.as_mut().unwrap().schedule.after.insert(id(3));
    to_project(&mut app);
    press(&mut app, KeyCode::Right);
    assert!(form(&app).schedule.after.is_empty());
    assert!(form(&app).has_text(), "the mark would be lost");
    press(&mut app, KeyCode::Left);
    assert!(form(&app).schedule.after.contains(&id(3)));
}

#[test]
fn the_same_project_again_changes_nothing() {
    let mut app = shop();
    type_keys(&mut app, "n");
    give_agents(&mut app, &["claude"]);
    app.form.as_mut().unwrap().schedule.after.insert(id(3));
    let mut open = app.form.take().unwrap();
    let same = app.spaces.shown().number;
    app.put_into(&mut open, same);
    assert!(open.agents.is_some());
    assert_eq!(open.schedule.after.len(), 1);
    assert!(app.asks.is_empty());
}

#[test]
fn each_project_has_its_own_issues_which_are_asked_for_once() {
    let mut app = shop();
    type_keys(&mut app, "nMine");
    app.asks.clear();
    press(&mut app, control('t'));
    let [(project, dialog)] = &asked_for_issues(&mut app)[..] else {
        panic!("asked for once");
    };
    assert_eq!(project, "api");
    app.answered(answers::issues(*dialog, Ok(listing(5, "Of the api"))));
    // Marks the issue.
    press(&mut app, KeyCode::Tab);
    app.form.as_mut().unwrap().review.marked.insert(5);
    assert_eq!(form(&app).row, Some(Row::Project));

    press(&mut app, KeyCode::Right);
    assert!(form(&app).review.marked.is_empty());
    assert!(form(&app).has_text(), "the mark would be lost");
    let [(project, dialog)] = &asked_for_issues(&mut app)[..] else {
        panic!("asked for once");
    };
    assert_eq!(project, "web");
    app.answered(answers::issues(*dialog, Ok(listing(6, "Of the web"))));
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("Of the web"), "{shown}");
    assert!(!shown.contains("Of the api"), "{shown}");

    press(&mut app, KeyCode::Left);
    assert_eq!(asked_for_issues(&mut app), []);
    assert!(form(&app).review.marked.contains(&5));
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("Of the api"), "{shown}");

    // The text without an issue is the same for each project.
    press(&mut app, KeyCode::Right);
    press(&mut app, control('t'));
    assert_eq!(form(&app).way, Way::Write);
    assert_eq!(form(&app).text.text(), "Mine");
}

/// The dialog for a new task of `api`, with issue 5 marked, after the user went on to `web`.
fn marked_in_api() -> App {
    let mut app = shop();
    type_keys(&mut app, "n");
    app.asks.clear();
    press(&mut app, control('t'));
    let dialog = asked_for_issues(&mut app).remove(0).1;
    app.answered(answers::issues(dialog, Ok(listing(5, "Of the api"))));
    app.form.as_mut().unwrap().review.marked.insert(5);
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Right);
    press(&mut app, control('t'));
    app
}

#[test]
fn what_is_marked_for_another_project_is_there_after_a_task_was_started() {
    let mut app = marked_in_api();
    type_keys(&mut app, "Fix it");
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    let (number, asked) = answers::asked(app.asks.pop().unwrap());
    let done = answers::granted(&app, number, asked);
    app.answered(done);

    assert_eq!(goes_to(&app), "api");
    assert!(form(&app).review.marked.contains(&5));
    assert!(!form(&app).sending);
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("Of the api"), "{shown}");
    let says = "Started in web. This is left for api.";
    assert!(shown.contains(says), "{shown}");
    // Nothing is left for a third time.
    press(&mut app, KeyCode::Esc);
    assert!(app.form.is_none());
    assert!(said(&app).starts_with("web: "), "{}", said(&app));
}

#[test]
fn what_is_marked_for_a_project_that_left_the_group_goes_to_no_other_one() {
    let mut app = marked_in_api();
    type_keys(&mut app, "Fix it");
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    let (number, asked) = answers::asked(app.asks.pop().unwrap());
    let done = answers::granted(&app, number, asked);
    tell_groups(&mut app, &[("shop", "shop", &["app", "web"])]);
    app.answered(done);
    assert!(app.form.is_none());
}

#[test]
fn closing_the_dialog_opens_the_task_again_that_was_open_behind_it() {
    let beside = |app: &mut App| {
        screen(app, SIZE);
        click(app, (0, 0));
    };
    let at_the_mark = |app: &mut App| {
        screen(app, SIZE);
        let mark = app.hits.place(&Does::Close).unwrap();
        click(app, (mark.x, mark.y));
    };
    let esc = |app: &mut App| press(app, KeyCode::Esc);
    let ways: [&dyn Fn(&mut App); 3] = [&esc, &beside, &at_the_mark];
    for close in ways {
        for talks in [false, true] {
            let mut app = shop();
            press(&mut app, KeyCode::Enter);
            if talks {
                app.open_talk(id(3));
            }
            app.open_form(Purpose::New, "", "");
            to_project(&mut app);
            press(&mut app, KeyCode::Right);
            press(&mut app, KeyCode::Right);
            assert_eq!(goes_to(&app), "app");
            close(&mut app);
            assert!(app.form.is_none());
            assert_eq!(goes_to(&app), "api");
            assert_eq!(app.details.as_ref().map(|open| open.task), Some(id(3)));
            assert_eq!(app.talk.is_some(), talks);
        }
    }
}

#[test]
fn closing_the_dialog_opens_the_task_that_was_open_and_not_the_chosen_one() {
    let start = || {
        let mut app = all_in_shop(&[
            ("api", some(&[3, 4], NeedsReview)),
            ("web", some(&[7], Running)),
        ]);
        app.give_the_board_the_keys();
        app.choose(card_in(&app, "api", 3));
        app
    };
    // Task 4 is opened from the details of task 3, which stays chosen.
    let mut app = start();
    app.open_details_of(id(4));
    app.open_form(Purpose::New, "", "");
    to_project(&mut app);
    press(&mut app, KeyCode::Right);
    assert_eq!(goes_to(&app), "web");
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.details.as_ref().map(|open| open.task), Some(id(4)));

    // The project of that task has left the group meanwhile.
    let mut app = start();
    app.open_details_of(id(4));
    app.open_form(Purpose::New, "", "");
    to_project(&mut app);
    press(&mut app, KeyCode::Right);
    tell_groups(&mut app, &[("shop", "shop", &["web"])]);
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.spaces.shown_entry(), Entry::Project(name("api")));
    assert_eq!(app.details.as_ref().map(|open| open.task), Some(id(4)));
}

#[test]
fn a_conversation_opens_over_its_own_task_while_the_closed_tasks_are_listed() {
    let mut tasks = some(&[3], TaskState::Dropped);
    tasks.extend(some(&[4], Running));
    let mut app = all_in_shop(&[("api", tasks), ("web", vec![])]);
    app.give_the_board_the_keys();
    type_keys(&mut app, "v");
    assert_eq!(app.current(), Some(id(3)));
    app.open_talk(id(4));
    assert_eq!(app.details.as_ref().map(|open| open.task), Some(id(4)));
}

/// The daemon tells that `project` has only `tasks` now.
fn has_now(app: &mut App, project: &str, tasks: &[u64]) {
    let number = app.spaces.by_project(&name(project)).unwrap().number;
    let snapshot = nook_core::protocol::Snapshot {
        seq: 9,
        tasks: some(tasks, Running),
    };
    let snapshot = nook_core::protocol::Response::Snapshot(snapshot);
    app.daemon(number, crate::app::Update::Message(snapshot));
}

/// Answers what was asked last with what it asks for. The new task is task 1.
fn grant_last(app: &mut App) {
    let (number, asked) = answers::asked(app.asks.pop().expect("nothing was asked"));
    let done = match asked {
        // The issue that is marked here is none of the fixtures.
        Asked::Several(_) => answers::issues_planned(number, Ok(planned(&[52]))),
        asked => answers::granted(app, number, asked),
    };
    app.answered(done);
}

/// Starts the tasks of the marked issues in the dialog that is open.
fn start_the_marked(app: &mut App) {
    app.asks.clear();
    press(app, KeyCode::Enter);
    assert_eq!(form(app).way, Way::Review);
    grant_last(app);
    screen(app, SIZE);
    press(app, KeyCode::Enter);
    grant_last(app);
}

/// Where the user is: the project, the chosen task, and the task of the open conversation.
fn place(app: &App) -> (&str, Option<u64>, Option<u64>) {
    let talk = app.talk.as_ref().map(|talk| talk.task.get());
    (goes_to(app), app.current().map(TaskId::get), talk)
}

/// When the event of the new task comes.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Comes {
    BeforeTheAnswer,
    AfterIt,
    AfterTheDialog,
}

/// Starts task 1 in `web`, after which the dialog for the rest in `api` is open. `close`
/// closes that.
fn start_and_close(talks: bool, comes: Comes, close: &dyn Fn(&mut App)) -> App {
    let mut app = marked_in_api();
    type_keys(&mut app, "Fix it");
    app.form.as_mut().unwrap().talks = talks;
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    let arrives = |app: &mut App, at: Comes| {
        if comes == at && app.spaces.by_project(&name("web")).is_some() {
            has_now(app, "web", &[1, 7]);
        }
    };
    arrives(&mut app, Comes::BeforeTheAnswer);
    grant_last(&mut app);
    arrives(&mut app, Comes::AfterIt);
    assert_eq!(goes_to(&app), "api", "the dialog for the rest is open");
    assert!(form(&app).review.marked.contains(&5));
    close(&mut app);
    assert!(app.form.is_none());
    arrives(&mut app, Comes::AfterTheDialog);
    app
}

const ALWAYS: [Comes; 3] = [
    Comes::BeforeTheAnswer,
    Comes::AfterIt,
    Comes::AfterTheDialog,
];

#[test]
fn a_new_conversation_is_there_after_the_dialog_for_the_rest_whenever_its_event_comes() {
    let ways: [&dyn Fn(&mut App); 2] = [&|app| press(app, KeyCode::Esc), &start_the_marked];
    for close in ways {
        for comes in ALWAYS {
            let app = start_and_close(true, comes, close);
            assert_eq!(place(&app), ("web", Some(1), Some(1)), "{comes:?}");
        }
    }
}

#[test]
fn a_new_conversation_is_there_if_the_project_of_the_rest_is_gone() {
    for comes in ALWAYS {
        let app = start_and_close(true, comes, &|app| {
            tell_projects(app, &["app", "web"], &[("shop", "shop", &["app", "web"])]);
        });
        assert_eq!(place(&app), ("web", Some(1), Some(1)), "{comes:?}");
    }
}

#[test]
fn a_new_task_is_chosen_after_the_dialog_for_the_rest_whenever_its_event_comes() {
    for comes in ALWAYS {
        let app = start_and_close(false, comes, &|app| press(app, KeyCode::Esc));
        assert_eq!(place(&app), ("web", Some(1), None), "{comes:?}");
        // If the rest is started too, its task is the last one.
        let mut app = start_and_close(false, comes, &start_the_marked);
        has_now(&mut app, "api", &[1, 3]);
        assert_eq!(place(&app), ("api", Some(1), None), "{comes:?}");
    }
}

#[test]
fn a_new_task_whose_project_is_gone_is_looked_for_in_no_other_one() {
    let app = start_and_close(true, Comes::AfterTheDialog, &|app| {
        tell_projects(app, &["app", "api"], &[("shop", "shop", &["app", "api"])]);
        press(app, KeyCode::Esc);
        has_now(app, "app", &[1, 3]);
        has_now(app, "api", &[1, 3]);
    });
    assert!(app.talk.is_none());
}

#[test]
fn of_two_new_conversations_the_last_one_is_there() {
    let mut app = marked_in_api();
    type_keys(&mut app, "Fix it");
    app.form.as_mut().unwrap().talks = true;
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    grant_last(&mut app);
    // The rest is not started, but another conversation is.
    let open = app.form.as_mut().unwrap();
    open.review.marked.clear();
    press(&mut app, control('t'));
    app.form.as_mut().unwrap().talks = true;
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    grant_last(&mut app);
    has_now(&mut app, "web", &[1, 7]);
    has_now(&mut app, "api", &[1, 3]);
    assert_eq!(place(&app), ("api", Some(1), Some(1)));
}

#[test]
fn the_dialog_for_the_rest_keeps_the_agent_that_was_marked() {
    let mut app = marked_in_api();
    type_keys(&mut app, "Fix it");
    app.asks.push(Ask {
        want: Want::Agents(name("web")),
        then: Then::Agents {
            form: form(&app).number,
        },
    });
    give_agents(&mut app, &["claude", "codex"]);
    app.form.as_mut().unwrap().chosen = Some("codex".to_owned());
    assert_eq!(started_with(&mut app), Some("codex".to_owned()));
    grant_last(&mut app);
    assert_eq!(goes_to(&app), "api");

    // Its agents have not come yet when the tasks of the issues are to start.
    let agents = std::mem::take(&mut app.asks);
    press(&mut app, KeyCode::Enter);
    grant_last(&mut app);
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("reading nook.toml"), "{shown}");
    assert_eq!(started_with(&mut app), None);
    app.asks = agents;
    give_agents(&mut app, &["claude"]);
    let shown = screen(&mut app, SIZE);
    let instead = "api has no agent codex. claude is taken instead.";
    assert!(shown.contains(instead), "{shown}");
    assert_eq!(started_with(&mut app), Some("claude".to_owned()));
}

#[test]
fn a_task_that_is_gone_meanwhile_is_not_opened_again() {
    let mut app = shop();
    press(&mut app, KeyCode::Enter);
    let api = app.spaces.shown().number;
    type_keys(&mut app, "n");
    to_project(&mut app);
    press(&mut app, KeyCode::Right);
    let none = nook_core::protocol::Snapshot {
        seq: 9,
        tasks: Vec::new(),
    };
    let none = nook_core::protocol::Response::Snapshot(none);
    app.daemon(api, crate::app::Update::Message(none));
    press(&mut app, KeyCode::Esc);
    assert!(app.details.is_none());
}

#[test]
fn the_box_under_the_board_never_has_the_results_of_a_task_of_another_project() {
    let size = (160, 60);
    let mut app = shop();
    app.choose(card_in(&app, "web", 7));
    app.choose(card_in(&app, "api", 3));
    render(&mut app, size.0, size.1);
    type_keys(&mut app, "n");
    to_project(&mut app);
    press(&mut app, KeyCode::Right);
    app.settle_details();
    assert_eq!(app.wanted().map(|it| it.task), Some(id(7)));
    let mut of_web = like_the_design().1;
    of_web.details.task.id = id(7);
    give_results(&mut app, of_web);
    assert!(app.glance().is_some());

    let shown = screen(&mut app, size);

    assert!(shown.contains("─ task 3 · api"), "{shown}");
    assert!(!shown.contains("high risk"), "{shown}");
    assert!(!shown.contains("gates  "), "{shown}");
}

#[test]
fn issues_that_had_not_come_are_asked_for_again() {
    let mut app = shop();
    type_keys(&mut app, "n");
    app.asks.clear();
    press(&mut app, control('t'));
    let first = asked_for_issues(&mut app).remove(0).1;
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Right);
    // This one is for a project that is not chosen anymore.
    app.answered(answers::issues(first, Ok(listing(5, "Of the api"))));
    assert!(!screen(&mut app, SIZE).contains("Of the api"));
    app.asks.clear();
    press(&mut app, KeyCode::Left);
    let again = asked_for_issues(&mut app);
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].0, "api");
}

#[test]
fn no_issues_are_asked_for_while_the_text_is_shown() {
    let mut app = shop();
    type_keys(&mut app, "n");
    app.asks.clear();
    to_project(&mut app);
    press(&mut app, KeyCode::Right);
    assert_eq!(asked_for_issues(&mut app), []);
}

#[test]
fn what_was_written_for_an_issue_of_another_project_would_be_lost() {
    let mut app = shop();
    type_keys(&mut app, "n");
    app.asks.clear();
    press(&mut app, control('t'));
    let dialog = asked_for_issues(&mut app).remove(0).1;
    app.answered(answers::issues(dialog, Ok(listing(5, "Of the api"))));
    type_keys(&mut app, "\nand more");
    // The text of an issue stays with its project.
    assert!(!form(&app).rows().contains(&Row::Project));
    press(&mut app, control('t'));
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Right);
    assert!(form(&app).group.has_text());
    assert!(form(&app).has_text());

    let mut app = shop();
    type_keys(&mut app, "n");
    to_project(&mut app);
    press(&mut app, KeyCode::Right);
    assert!(!form(&app).has_text(), "nothing was written");
}

#[test]
fn the_title_of_a_dialog_names_the_project_where_it_reads_well() {
    let app = shop();
    for (title, task, says) in [
        ("Approve task 3", Some(id(3)), "Approve task 3 · api"),
        ("Drop task 3?", Some(id(3)), "Drop task 3 · api?"),
        (
            "Merge the pull request of task 3 now",
            Some(id(3)),
            "Merge the pull request of task 3 · api now",
        ),
        ("New task", None, "New task · api"),
        ("Merge it?", Some(id(3)), "Merge it · api?"),
    ] {
        assert_eq!(app.titled(title, task), says);
    }
    let alone = grouped(Scheme::Plain);
    assert_eq!(alone.titled("New task", None), "New task");
}

#[test]
fn a_long_name_of_a_project_is_cut_in_the_title() {
    let long = "a-project-with-a-very-long-name";
    let app = all_in_shop(&[(long, vec![]), ("api", vec![])]);
    let title = app.titled("New task", None);
    assert_eq!(title, "New task · a-project-with-a-very-l…");
}

#[test]
fn at_80_columns_the_project_of_a_new_task_can_be_chosen_too() {
    let mut app = shop();
    type_keys(&mut app, "n");
    let shown = screen(&mut app, (80, 24));
    assert!(shown.contains("project"), "{shown}");
    for project in ["app", "api", "web"] {
        let number = app.spaces.by_project(&name(project)).unwrap().number;
        let place = app.hits.place(&Does::InProject(number));
        assert!(place.is_some(), "{project} is not in\n{shown}");
    }
}
