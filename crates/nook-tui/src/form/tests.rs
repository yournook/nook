use std::time::Duration;

use nook_protocol::cause::{Cause, CauseKind, NeedsYou};
use nook_protocol::event::Verdict;
use nook_protocol::protocol::{Request, Response};
use nook_protocol::pull_request::{PullRequestState, PullRequestStatus};
use nook_protocol::queue::Priority;
use nook_protocol::scheduler::{NewTask, Work};
use nook_protocol::status::TaskReport;
use nook_protocol::task::{Task, TaskId, TaskState};
use nook_protocol::terminal::TerminalSize;
use nook_protocol::usage::LimitKind;
use nook_protocol::worktree::{DropOutcome, Ended};

use crate::action::Action;
use crate::app::{App, Bottom, Link};
use crate::asker::{Answer, Ask, Got, Then, Want};
use crate::fixtures::answers::{self, Asked};
use crate::fixtures::*;
use crate::keys::action_with;
use crate::parts::control;
use crate::session::What;
use crate::theme::Scheme;
use crate::ui::Does;
use nook_client::ui_settings::Keys;

use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind,
};
use ratatui::layout::Rect;

pub(super) fn said_of(purpose: super::Purpose, response: &Response, goes_on: bool) -> Bottom {
    super::said::said(purpose, response, goes_on, true, &Keys::default())
}

pub(super) const SIZES: [(u16, u16); 2] = [(120, 34), (80, 24)];

pub(super) fn click_on(app: &mut App, area: Rect) {
    click(app, (area.x, area.y));
}

/// A task in each state that allows something, with task 1 in `state` chosen.
pub(super) fn board(state: TaskState, size: (u16, u16)) -> App {
    let mut app = app(
        Scheme::Plain,
        vec![
            Task {
                note: Some("The mailer can hang".to_owned()),
                ..task(1, state, "why", 1)
            },
            task(2, TaskState::NeedsReview, "why", 1),
            task(3, TaskState::NeedsReview, "why", 1),
        ],
    );
    render(&mut app, size.0, size.1);
    app.spaces.shown_mut().select(id(1));
    app.settle_details();
    app
}

/// Leaves out what reads the agents.
pub(super) fn requests(app: &mut App) -> Vec<(u64, super::Purpose, Request)> {
    let asks = app.asks.drain(..).map(answers::asked);
    asks.filter_map(|asked| match asked {
        (form, Asked::Do(_, purpose, request)) => Some((form, purpose, *request)),
        _ => None,
    })
    .collect()
}

#[track_caller]
pub(super) fn nothing_sent(app: &mut App) {
    assert_eq!(requests(app), Vec::new());
}

#[track_caller]
pub(super) fn only_request(app: &mut App) -> (u64, super::Purpose, Request) {
    let mut all = requests(app);
    assert_eq!(all.len(), 1, "{all:?}");
    all.remove(0)
}

#[track_caller]
pub(super) fn refuse(app: &mut App, error: &str) {
    let (form, purpose, _) = only_request(app);
    let project = app.spaces.shown().project.clone();
    app.answered(answers::done(form, project, purpose, Err(error.to_owned())));
}

pub(super) fn give_agents(app: &mut App, names: &[&str]) {
    let Some((form, Asked::Agents)) = app.asks.pop().map(answers::asked) else {
        panic!("the agents were not asked for");
    };
    let agents = names.iter().map(|&name| name.to_owned()).collect();
    app.answered(answers::agents(form, Ok(agents)));
}

/// The task is like `task` now. Nook pushes nothing.
pub(super) fn done(
    app: &mut App,
    (form, purpose, request): (u64, super::Purpose, Request),
    task: TaskReport,
) {
    let response = match request {
        Request::DecideTask { .. } => Response::TaskDecided {
            task: Box::new(task),
            is_pushed: false,
        },
        _ => Response::Task(Box::new(task)),
    };
    app.answered(answers::done(
        form,
        app.spaces.shown().project.clone(),
        purpose,
        Ok(Box::new(response)),
    ));
}

pub(super) fn closed() -> PullRequestStatus {
    in_state(github(), PullRequestState::Closed)
}

#[test]
fn a_task_that_never_ran_is_said_to_be_cancelled_and_not_dropped() {
    for (outcome, expected) in [
        (DropOutcome::Cancelled, "Cancelled task 1."),
        (
            DropOutcome::WorktreeRemoved { saved: None },
            "Dropped task 1.",
        ),
    ] {
        let ended = Ended {
            task: Box::new(task(1, TaskState::Dropped, "why", 1).into()),
            worktree: "/w".into(),
            outcome,
            teardown_failure: None,
            left: None,
        };
        let expected = format!("{expected} v shows the closed tasks.");
        assert_eq!(super::drop::said(&ended, &Keys::default()), expected);
    }
}

pub(super) fn ready_to_merge(keys: &str) -> App {
    let mut app = app(Scheme::Plain, vec![with_status(1, github(), 60)]);
    render(&mut app, 120, 34);
    type_keys(&mut app, keys);
    app
}

#[track_caller]
pub(super) fn nothing_sent_yet(app: &mut App, why: &str) {
    let error = app.form.as_ref().unwrap().error.as_deref();
    assert_eq!(error, Some(why));
    assert!(
        !app.asks
            .iter()
            .any(|ask| matches!(answers::of(ask), (_, Asked::Do(..))))
    );
}

const DIALOGS: [(char, TaskState); 11] = [
    ('n', TaskState::Passed),
    ('a', TaskState::NeedsReview),
    ('r', TaskState::NeedsReview),
    ('s', TaskState::Running),
    ('f', TaskState::Failed),
    ('t', TaskState::Failed),
    ('T', TaskState::Failed),
    ('c', TaskState::Failed),
    ('p', TaskState::Passed),
    ('D', TaskState::Passed),
    ('I', TaskState::NeedsReview),
];

#[test]
fn a_cancelled_dialog_sends_nothing() {
    for size in SIZES {
        for (key, state) in DIALOGS {
            for way_out in ["esc", "the button", "the cross", "outside"] {
                let mut app = board(state, size);
                let before = screen(&mut app, size);
                type_keys(&mut app, &key.to_string());
                let shown = screen(&mut app, size);
                assert!(shown.contains("esc Cancel"), "{key}: {shown}");

                let (frame, cross) = app.hits.window();
                match way_out {
                    "esc" => press(&mut app, KeyCode::Esc),
                    "the button" => {
                        let button = app.hits.button(KeyCode::Esc);
                        click_on(&mut app, button.unwrap());
                    }
                    "the cross" => click_on(&mut app, cross),
                    _ => click(&mut app, (frame.x - 1, frame.y)),
                }

                assert!(app.form.is_none(), "{key} {way_out}");
                nothing_sent(&mut app);
                app.pointer = None;
                assert_eq!(screen(&mut app, size), before, "{key} {way_out}");
            }
        }
    }
}

#[test]
fn a_click_outside_does_not_close_a_dialog_with_text_and_escape_does() {
    for (keys, row) in [
        ("r", 0),
        ("n", 0),
        ("n\t\t\t", 3),
        ("n\t\t\t\t", 4),
        ("a", 0),
    ] {
        let mut app = board(TaskState::NeedsReview, (120, 34));
        for key in keys.chars() {
            let code = if key == '\t' {
                KeyCode::Tab
            } else {
                KeyCode::Char(key)
            };
            press(&mut app, code);
        }
        type_keys(&mut app, "keep me");
        render(&mut app, 120, 34);

        click(&mut app, (0, 0));

        let shown = screen(&mut app, (120, 34));
        assert!(shown.contains("keep me"), "{keys:?} {row}: {shown}");
        assert!(
            shown.contains("Still open, to keep what you wrote."),
            "{shown}"
        );
        press(&mut app, KeyCode::Esc);
        assert!(app.form.is_none());
        nothing_sent(&mut app);
    }
}

#[test]
fn the_key_for_the_other_tab_does_nothing_in_a_dialog_without_tabs() {
    for key in ["r", "a", "D"] {
        let mut app = board(TaskState::NeedsReview, (120, 34));
        type_keys(&mut app, key);
        type_keys(&mut app, "keep me");
        let before = screen(&mut app, (120, 34));
        assert!(before.contains("keep me"), "{key}: {before}");

        app.event(Event::Key(control('t')));

        assert_eq!(screen(&mut app, (120, 34)), before, "{key}");
        assert!(
            !app.asks
                .iter()
                .any(|ask| matches!(answers::of(ask), (_, Asked::Issues)))
        );
    }
}

#[test]
fn a_new_task_gets_the_pasted_prompt_unchanged_and_the_other_rows() {
    let mut app = board(TaskState::Passed, (120, 34));
    let prompt = "  Fix the login\n\n- keep the limit\n\tand the test\n";

    press(&mut app, KeyCode::Char('n'));
    give_agents(&mut app, &["claude", "codex"]);
    app.event(Event::Paste(prompt.to_owned()));
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Right);
    press(&mut app, KeyCode::Tab);
    press(&mut app, KeyCode::Tab);
    type_keys(&mut app, "fix/login");
    press(&mut app, KeyCode::Tab);
    type_keys(&mut app, "src/** docs/*.md");
    press(&mut app, KeyCode::Enter);

    let asked = only_request(&mut app);
    let expected = Request::Run(NewTask {
        project: "app".parse().unwrap(),
        branch: Some("fix/login".to_owned()),
        agent: Some("codex".to_owned()),
        scope: vec!["src/**".parse().unwrap(), "docs/*.md".parse().unwrap()],
        work: Work::Prompt(prompt.to_owned()),
        issue: None,
        title: None,
        after: Vec::new(),
        priority: Priority::Normal,
        holds_merge: false,
    });
    assert_eq!(asked.2, expected);

    let created = task(4, TaskState::Queued, "waits for a slot", 0);
    done(&mut app, asked, created.clone().into());
    assert!(app.form.is_none());
    put(&mut app, created);
    assert_eq!(app.spaces.shown().selected, Some(id(4)));
    assert_eq!(
        app.bottom,
        Bottom::done("Created task 4 on nook/4. It waits for a slot.")
    );
}

#[test]
fn a_new_task_says_which_task_with_the_same_files_it_waits_for() {
    let mut app = board(TaskState::Passed, SIZES[0]);
    press(&mut app, KeyCode::Char('n'));
    type_keys(&mut app, "do it");
    press(&mut app, KeyCode::Enter);
    let asked = only_request(&mut app);
    done(&mut app, asked, crate::fixtures::same_files(4, 2).into());
    let says = "Created task 4 on nook/4. It waits because task 2 runs and may change the \
                same files.";
    assert_eq!(app.bottom, Bottom::done(says));
}

#[test]
fn a_changed_task_says_what_holds_it_back_now() {
    let said = |task: Task| {
        let purpose = super::Purpose::Act(Action::Change, id(4));
        let is_left = task.is_left_in_the_queue();
        let mut report = TaskReport::from(task);
        // As the daemon fills it in.
        report.needs_you = is_left.then(|| {
            let closed = Cause {
                kind: CauseKind::PullRequestClosed,
                text: "the pull request was closed without a merge".to_owned(),
                detail: None,
                over_at: None,
                look_at: Vec::new(),
            };
            Box::new(NeedsYou {
                causes: vec![closed],
                actions: Vec::new(),
            })
        });
        said_of(purpose, &Response::Task(Box::new(report)), false)
    };
    let lacked = |state, reason: &str| task(4, state, reason, 0);
    let with_id = |task: Task| Task { id: id(4), ..task };
    let you_decide = "because its pull request was closed, so you decide";
    for (task, waits) in [
        (
            crate::fixtures::same_files(4, 2),
            "because task 2 runs and may change the same files",
        ),
        (
            lacked(TaskState::Queued, "waiting for memory"),
            "for memory",
        ),
        // The daemon says so when there is enough memory again.
        (
            lacked(TaskState::Queued, "waiting for its turn"),
            "for a slot",
        ),
        (lacked(TaskState::Waiting, "not done"), "for other tasks"),
        (with_id(crate::fixtures::queued_and_closed()), you_decide),
        (with_id(crate::fixtures::waiting_and_closed()), you_decide),
    ] {
        let says = format!("Changed task 4. It waits {waits}.");
        assert_eq!(said(task), Bottom::done(says));
    }
}

#[test]
fn a_new_conversation_on_a_full_disk_says_so() {
    let reason = "a conversation needs no slot, although the disk of / has 1 GB free";
    let created = task(4, TaskState::Preparing, reason, 0);
    let said = said_of(
        super::Purpose::New,
        &Response::Task(Box::new(created.into())),
        false,
    );
    let says = "Created task 4 on nook/4. But the disk of / has 1 GB free.";
    assert_eq!(said, Bottom::done(says));
}

#[test]
fn a_long_prompt_is_shown_between_words_and_sent_without_the_breaks() {
    for size in SIZES {
        let mut app = board(TaskState::Passed, size);
        press(&mut app, KeyCode::Char('n'));
        give_agents(&mut app, &["claude"]);
        type_keys(&mut app, LONG_PROMPT);
        let shown = screen(&mut app, size);
        for row in [
            "│  Show a warning on the billing page when the trial of a customer ends  ",
            "│  in 3 days. Link to docs/billing.md from it.  ",
        ] {
            assert!(shown.contains(row), "{row}: {shown}");
        }
        press(&mut app, KeyCode::Enter);
        let Request::Run(NewTask {
            work: Work::Prompt(prompt),
            ..
        }) = only_request(&mut app).2
        else {
            panic!("no task was started");
        };
        assert_eq!(prompt, LONG_PROMPT);
    }
}

#[test]
fn a_new_task_can_begin_a_conversation_and_then_needs_no_prompt() {
    for by_mouse in [false, true] {
        let mut app = board(TaskState::Passed, (120, 34));
        press(&mut app, KeyCode::Char('n'));
        give_agents(&mut app, &["claude"]);
        if by_mouse {
            render(&mut app, 120, 34);
            let row = app.hits.place(&Does::Row(super::Row::Talk)).unwrap();
            click_on(&mut app, row);
        } else {
            for _ in 0..2 {
                press(&mut app, KeyCode::Tab);
            }
            press(&mut app, KeyCode::Char(' '));
        }
        assert!(screen(&mut app, (120, 34)).contains("[x] Talk with the agent"));
        press(&mut app, KeyCode::Enter);

        let asked = only_request(&mut app);
        let expected = Request::Run(NewTask {
            project: "app".parse().unwrap(),
            branch: None,
            agent: Some("claude".to_owned()),
            scope: Vec::new(),
            work: Work::Conversation(None),
            issue: None,
            title: None,
            after: Vec::new(),
            priority: Priority::Normal,
            holds_merge: false,
        });
        assert_eq!(asked.2, expected);

        let mut created = task(4, TaskState::Queued, "waits for a slot", 0);
        created.interactive = true;
        done(&mut app, asked, created.clone().into());
        assert!(app.talk.is_none());
        put(&mut app, created);
        assert_eq!(app.talk.as_ref().map(|talk| talk.task), Some(id(4)));
    }
}

#[test]
fn a_click_chooses_an_agent_and_a_row() {
    let mut app = board(TaskState::Passed, (120, 34));
    press(&mut app, KeyCode::Char('n'));
    give_agents(&mut app, &["claude", "codex"]);
    type_keys(&mut app, "Fix it");
    render(&mut app, 120, 34);
    let agent = app.hits.place(&Does::Agent("codex".to_owned())).unwrap();
    let branch = app.hits.place(&Does::Row(super::Row::Branch)).unwrap();

    click_on(&mut app, agent);
    click(&mut app, (branch.x + 10, branch.y));
    type_keys(&mut app, "b");
    press(&mut app, KeyCode::Enter);

    let Request::Run(NewTask { agent, branch, .. }) = only_request(&mut app).2 else {
        panic!("another request");
    };
    assert_eq!(
        (agent.as_deref(), branch.as_deref()),
        (Some("codex"), Some("b"))
    );
}

#[test]
fn a_click_on_the_mark_of_names_left_out_chooses_the_next_of_them() {
    let mut app = board(TaskState::Passed, (80, 24));
    press(&mut app, KeyCode::Char('n'));
    let agents = ["one", "two", "three", "four"].map(|name| format!("{name}-of-the-agents"));
    give_agents(&mut app, &agents.each_ref().map(String::as_str));
    type_keys(&mut app, "Fix it");

    // The mark at the right, and then the one at the left.
    for (next, mark) in [(2, "+2"), (0, "+1")] {
        let before = screen(&mut app, (80, 24));
        let place = app.hits.place(&Does::Agent(agents[next].clone())).unwrap();
        assert!(!before.contains(&agents[next]), "{before}");
        assert_eq!(usize::from(place.width), mark.len(), "{before}");
        click_on(&mut app, place);
        assert!(screen(&mut app, (80, 24)).contains(&agents[next]));
    }
    press(&mut app, KeyCode::Enter);

    let Request::Run(NewTask { agent, .. }) = only_request(&mut app).2 else {
        panic!("another request");
    };
    assert_eq!(agent.as_ref(), Some(&agents[0]));
}

#[test]
fn what_the_user_has_to_fill_in_is_asked_for_before_anything_is_sent() {
    for (keys, says) in [
        ("n", "The prompt is empty."),
        ("r", "Say why, so that the next attempt can do better."),
    ] {
        let mut app = board(TaskState::NeedsReview, (120, 34));
        type_keys(&mut app, keys);
        type_keys(&mut app, " ");
        press(&mut app, KeyCode::Enter);
        nothing_sent(&mut app);
        assert!(screen(&mut app, (120, 34)).contains(says), "{keys}");
    }
    let mut app = board(TaskState::NeedsReview, (120, 34));
    type_keys(&mut app, "nFix it");
    for _ in 0..4 {
        press(&mut app, KeyCode::Tab);
    }
    type_keys(&mut app, "/src");
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);
    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains("must be relative to the root"), "{shown}");
}

#[test]
fn a_retry_sends_only_what_the_user_adds_and_keeps_the_agent() {
    let overview = task(1, TaskState::Failed, "test: exit code 1", 1);
    let retry = |keys: &str| {
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        render(&mut app, 120, 34);
        let mut results = results(&overview);
        results.details.agent = Some("codex".to_owned());
        give_results(&mut app, results);
        type_keys(&mut app, "T");
        give_agents(&mut app, &["claude", "codex"]);
        app.asks.clear();
        type_keys(&mut app, keys);
        press(&mut app, KeyCode::Enter);
        match only_request(&mut app).2 {
            Request::RetryTask { prompt, agent, .. } => (prompt, agent),
            other => panic!("{other:?}"),
        }
    };

    let codex = Some("codex".to_owned());
    for nothing in ["", " "] {
        assert_eq!(retry(nothing), (None, codex.clone()));
    }
    assert_eq!(retry("Go on"), (Some("Go on".to_owned()), codex));
}

#[test]
fn a_refusal_is_shown_in_the_dialog_and_nothing_else_happens() {
    let mut app = board(TaskState::NeedsReview, (120, 34));
    type_keys(&mut app, "rToo slow");
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Enter);
    type_keys(&mut app, "x");
    refuse(&mut app, "Task 1 is passed");

    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains("Task 1 is passed"), "{shown}");
    assert!(shown.contains(" Too slow "), "{shown}");
    assert_eq!(app.spaces.shown().selected, Some(id(1)));
    nothing_sent(&mut app);
}

/// Protects `docs/task-model.md#what-you-decide-is-about-the-run-that-you-saw`.
#[test]
fn each_action_names_the_run_that_was_shown_until_the_user_hears_of_another() {
    let in_state_of = |state| task(1, state, "why", 1);
    let with_runs = |runs, overview: &Task| Task {
        runs,
        ..overview.clone()
    };
    for (action, overview, typed) in vec![
        (
            Action::Reject,
            in_state_of(TaskState::NeedsReview),
            "Too slow",
        ),
        (Action::Stop, in_state_of(TaskState::Running), ""),
        (Action::Change, in_state_of(TaskState::Queued), ""),
        (Action::Resume, in_state_of(TaskState::Failed), ""),
        (Action::Retry, in_state_of(TaskState::Failed), ""),
        (Action::Prompt, waits_for_retry(), "Be quick"),
        (Action::NoResume, resumes_after(Duration::from_hours(1)), ""),
        (Action::Update, behind(), ""),
        (Action::Recheck, in_state_of(TaskState::NeedsReview), ""),
        (Action::Close, with_status(1, github(), 60), ""),
        (Action::Drop, in_state_of(TaskState::Failed), ""),
    ] {
        let mut app = app(Scheme::Plain, vec![with_runs(3, &overview)]);
        render(&mut app, 120, 34);
        give_results(&mut app, results(&with_runs(3, &overview)));
        app.act(action, "");
        render(&mut app, 120, 34);
        type_keys(&mut app, typed);
        if action == Action::Change {
            press(&mut app, KeyCode::Right);
        }
        put(&mut app, with_runs(4, &overview));
        give_results(&mut app, results(&with_runs(4, &overview)));
        let confirm = |app: &mut App| {
            let is_resume = |ask: &Ask| matches!(answers::asked(ask.clone()).1, Asked::Resume(..));
            app.asks.retain(is_resume);
            if !app.asks.is_empty() {
                give_resume(app, None);
            }
            render(app, 120, 34);
            app.asks.clear();
            press(app, KeyCode::Enter);
            let (form, purpose, request) = only_request(app);
            let sent = serde_json::to_value(&request).unwrap();
            (form, purpose, sent["run"].as_u64())
        };
        let project = app.spaces.shown().project.clone();

        let (form, purpose, run) = confirm(&mut app);
        assert_eq!(run, Some(3), "{action:?}");
        // The request can have been done.
        let lost = Err("the connection was lost".to_owned());
        app.answered(answers::done(form, project.clone(), purpose, lost));
        let (form, purpose, run) = confirm(&mut app);
        assert_eq!(run, Some(3), "{action:?}");
        // The board is not as far as the refusal.
        app.answered(answers::ran_again((form, purpose), project, 5));
        assert_eq!(confirm(&mut app).2, Some(5), "{action:?}");
    }
}

/// The task is at the run `runs`, and so are its results.
fn at_run(runs: u32) -> Task {
    Task {
        runs,
        ..task(1, TaskState::NeedsReview, "why", 1)
    }
}

/// Protects `docs/task-model.md#what-you-decide-is-about-the-run-that-you-saw`.
#[test]
fn a_dialog_over_the_details_is_about_the_run_that_they_show() {
    let results_of = |runs| {
        let mut results = results(&at_run(runs));
        results.details.runs = runs;
        results
    };
    let mut app = app(Scheme::Plain, vec![at_run(3)]);
    render(&mut app, 120, 34);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.run_on_screen(id(1)), Some(3), "only the board has one");
    render(&mut app, 120, 34);
    give_results(&mut app, results_of(3));
    render(&mut app, 120, 34);

    // The results of this run are still being read.
    put(&mut app, at_run(4));
    render(&mut app, 120, 34);
    type_keys(&mut app, "rToo slow");
    press(&mut app, KeyCode::Enter);

    let sent = only_request(&mut app).2;
    assert!(
        matches!(sent, Request::DecideTask { run: Some(3), .. }),
        "{sent:?}"
    );
    press(&mut app, KeyCode::Esc);
    type_keys(&mut app, "i");
    let talks = app.asks.drain(..).find_map(|ask| match ask.want {
        Want::Daemon(_, request) => match *request {
            Request::StartConversation { run, .. } => Some(run),
            _ => None,
        },
        _ => None,
    });
    assert_eq!(talks, Some(Some(3)), "a conversation is about it too");
    render(&mut app, 120, 34);
    give_results(&mut app, results_of(4));
    assert_eq!(app.run_on_screen(id(1)), Some(4));
    put(
        &mut app,
        Task {
            id: id(2),
            ..at_run(7)
        },
    );
    assert_eq!(
        app.run_on_screen(id(2)),
        Some(7),
        "the details show another"
    );
}

/// Protects `docs/task-model.md#what-you-decide-is-about-the-run-that-you-saw`.
#[test]
fn what_is_pressed_before_the_refusal_was_drawn_does_nothing_and_does_not_hide_it() {
    const SAYS: &str = "Task 1 ran again since you looked at it";
    let mut app = app(Scheme::Plain, vec![at_run(3)]);
    render(&mut app, 120, 34);
    type_keys(&mut app, "rToo slow");
    press(&mut app, KeyCode::Enter);
    let (form, purpose, _) = only_request(&mut app);
    let project = app.spaces.shown().project.clone();
    put(&mut app, at_run(4));
    app.answered(answers::ran_again((form, purpose), project, 4));

    press(&mut app, KeyCode::Enter);
    type_keys(&mut app, "!");
    press(&mut app, KeyCode::Enter);

    nothing_sent(&mut app);
    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains(SAYS), "{shown}");
    assert!(shown.contains("Too slow!"), "{shown}");
    press(&mut app, KeyCode::Enter);
    let (form, purpose, sent) = only_request(&mut app);
    assert!(
        matches!(sent, Request::DecideTask { run: Some(4), .. }),
        "{sent:?}"
    );
    let shown = screen(&mut app, (120, 34));
    assert!(!shown.contains(SAYS), "it is about run 4 now: {shown}");

    let project = app.spaces.shown().project.clone();
    let lost = Err("the connection was lost".to_owned());
    app.answered(answers::done(form, project, purpose, lost));
    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains("The connection was lost"), "{shown}");
    assert!(!shown.contains(SAYS), "{shown}");
}

#[test]
fn that_the_task_ran_again_goes_away_once_the_user_goes_on() {
    let mut app = app(Scheme::Plain, vec![at_run(3)]);
    render(&mut app, 120, 34);
    type_keys(&mut app, "rToo slow");
    press(&mut app, KeyCode::Enter);
    let (form, purpose, _) = only_request(&mut app);
    let project = app.spaces.shown().project.clone();
    app.answered(answers::ran_again((form, purpose), project, 4));
    assert!(screen(&mut app, (120, 34)).contains("ran again"));

    type_keys(&mut app, "!");

    assert!(!screen(&mut app, (120, 34)).contains("ran again"));
}

#[test]
fn what_the_user_can_do_next_stays_and_what_is_only_confirmed_goes_away() {
    let answer = |purpose, state| {
        let response = Response::Task(Box::new(task(1, state, "why", 1).into()));
        said_of(purpose, &response, false)
    };
    let act = |action| super::Purpose::Act(action, id(1));
    let ended = TaskState::Error;
    for (purpose, state, said) in [
        (super::Purpose::New, ended, "Created task 1 on nook/1."),
        (act(Action::Stop), ended, "Stopped task 1."),
        (act(Action::Fix), ended, "The agent fixes task 1."),
        (act(Action::Resume), ended, "The agent of task 1 goes on."),
        (act(Action::Retry), ended, "Task 1 runs again."),
        (act(Action::PullRequest), ended, "Pushed task 1."),
        (
            act(Action::Recheck),
            ended,
            "The gates of task 1 run again.",
        ),
    ] {
        assert_eq!(answer(purpose, state), Bottom::done(said));
    }
    for (action, said) in [
        (
            Action::Approve,
            "Approved task 1. Nothing is merged. Merging stays with you.",
        ),
        (
            Action::Reject,
            "Rejected task 1. t resumes it, T retries it.",
        ),
        (Action::Drop, "Dropped task 1. v shows the closed tasks."),
    ] {
        let stays = Bottom::Message(said.to_owned());
        assert_eq!(answer(act(action), ended), stays);
    }
    // Such as after a conversation in which nothing happened.
    let as_before = Bottom::Message("Task 1 has ended, and is failed.".to_owned());
    assert_eq!(answer(act(Action::Stop), TaskState::Failed), as_before);
    let says = "Stopped the conversation about task 1. Its gates come next.";
    let checked = Bottom::Message(says.to_owned());
    assert_eq!(answer(act(Action::Stop), TaskState::Verifying), checked);
}

#[test]
fn a_run_that_does_not_start_yet_says_what_it_waits_for() {
    let (disk, memory) = ("waiting for space on the disk", "waiting for memory");
    for (state, reason, what) in [
        (TaskState::Queued, "why", "a slot"),
        (TaskState::Queued, disk, "space on the disk"),
        (TaskState::Queued, memory, "memory"),
        (TaskState::Waiting, memory, "other tasks"),
    ] {
        let response = Response::Task(Box::new(task(1, state, reason, 1).into()));
        for (action, then) in [
            (Action::Fix, "is then fixed"),
            (Action::Resume, "then goes on"),
            (Action::Retry, "then runs again"),
        ] {
            let purpose = super::Purpose::Act(action, id(1));
            assert_eq!(
                said_of(purpose, &response, false),
                Bottom::done(format!("Task 1 waits for {what} and {then}."))
            );
        }
    }

    // Nothing starts it but the user.
    let conflicted = crate::fixtures::conflicted(1).into();
    assert_eq!(
        crate::prompt_form::said(&conflicted),
        "Changed what task 1 is asked. It still waits for you to solve a conflict."
    );
}

#[test]
fn an_answer_after_the_dialog_was_closed_is_still_said() {
    for result in [Ok(()), Err("it has ended".to_owned())] {
        let mut app = board(TaskState::Running, (120, 34));
        press(&mut app, KeyCode::Char('s'));
        press(&mut app, KeyCode::Enter);
        let (form, purpose, _) = only_request(&mut app);
        press(&mut app, KeyCode::Esc);
        type_keys(&mut app, "/abc");

        let stopped = task(1, TaskState::Error, "stopped", 0);
        let result = result.map(|()| Box::new(Response::Task(Box::new(stopped.into()))));
        let expected = match &result {
            Ok(_) => Bottom::done("Stopped task 1."),
            Err(_) => Bottom::Wrong("Task 1 was not stopped: it has ended".to_owned()),
        };
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            result,
        ));

        assert!(matches!(app.bottom, Bottom::Find(_)), "the field stays");
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.bottom, expected);
    }
}

/// The answer comes before or after the event.
fn decide(app: &mut App, keys: &str, now: &Task, event_first: bool) {
    type_keys(app, keys);
    press(app, KeyCode::Enter);
    let asked = only_request(app);
    if event_first {
        put(app, now.clone());
    }
    done(app, asked, now.clone().into());
    if !event_first {
        put(app, now.clone());
    }
}

#[test]
fn after_an_action_on_the_board_it_goes_to_the_next_task() {
    for event_first in [true, false] {
        // Task 3 is the first and 1 the last of those that need the user.
        let mut app = board(TaskState::NeedsReview, (120, 34));
        let checking = task(3, TaskState::Verifying, "checks", 0);
        app.spaces.shown_mut().select(id(3));
        app.settle_details();
        type_keys(&mut app, "c");
        give_results(
            &mut app,
            results(&task(3, TaskState::NeedsReview, "why", 1)),
        );
        render(&mut app, 120, 34);
        decide(&mut app, "", &checking, event_first);
        assert_eq!(app.spaces.shown().selected, Some(id(2)), "{event_first}");
        assert_eq!(app.bottom, Bottom::done("The gates of task 3 run again."));

        // A rejected task still needs the user.
        let mut rejected = task(2, TaskState::Failed, "no", 0);
        rejected.previous_state = Some(TaskState::NeedsReview);
        decide(&mut app, "rno", &rejected, event_first);
        assert_eq!(app.spaces.shown().selected, Some(id(2)), "{event_first}");
    }
}

/// With the details of task 2 open, which is between 3 and 1 on the board.
fn details_of_2(state: TaskState) -> App {
    let mut app = board(TaskState::NeedsReview, (120, 34));
    put(&mut app, task(2, state, "why", 1));
    app.spaces.shown_mut().select(id(2));
    press(&mut app, KeyCode::Enter);
    give_results(&mut app, results(&task(2, state, "why", 1)));
    render(&mut app, 120, 34);
    assert_eq!(opened(&app), Some(id(2)));
    app
}

fn opened(app: &App) -> Option<TaskId> {
    app.details.as_ref().map(|details| details.task)
}

/// `docs/terminal-ui/actions.md`
#[test]
fn an_action_in_the_details_goes_back_to_the_board_and_to_the_next_task() {
    use TaskState::{Failed, NeedsReview, Passed, Queued, Running, Verifying};
    for (state, keys, now, next) in [
        // The approved task can get a pull request.
        (NeedsReview, "a", Passed, 1),
        // The rejected one still needs the user.
        (NeedsReview, "rno", Failed, 1),
        (NeedsReview, "c", Verifying, 1),
        (NeedsReview, "D", TaskState::Dropped, 1),
        (Failed, "T", Queued, 1),
        // It was not among those that need the user.
        (Running, "s", TaskState::Error, 3),
    ] {
        for event_first in [true, false] {
            let what = format!("{keys} {event_first}");
            let mut app = details_of_2(state);
            type_keys(&mut app, keys);
            render(&mut app, 120, 34);
            decide(&mut app, "", &task(2, now, "why", 0), event_first);
            assert_eq!(opened(&app), None, "{what}");
            assert_eq!(app.spaces.shown().selected, Some(id(next)), "{what}");
            let says = match keys {
                "a" => "Task 2 is approved. Choose it to open a pull request.",
                "rno" => "Rejected task 2. Choose it to resume or retry it.",
                _ => "",
            };
            assert!(screen(&mut app, (120, 34)).contains(says), "{what}");
            assert!(
                matches!(app.bottom, Bottom::Message(_) | Bottom::Done { .. }),
                "{what}: {:?}",
                app.bottom
            );
            // An `enter` too many only opens the next one.
            for _ in 0..4 {
                press(&mut app, KeyCode::Enter);
                render(&mut app, 120, 34);
            }
            nothing_sent(&mut app);
            assert!(app.form.is_none(), "{what}");
            assert_eq!(opened(&app), Some(id(next)), "{what}");
        }
    }
}

#[test]
fn a_dropped_task_that_runs_again_goes_from_the_closed_tasks_to_the_board() {
    for others in [true, false] {
        let mut app = board(TaskState::NeedsReview, (120, 34));
        put(&mut app, task(2, TaskState::Dropped, "why", 1));
        if !others {
            for other in [1, 3] {
                put(&mut app, task(other, TaskState::Running, "why", 1));
            }
        }
        type_keys(&mut app, "v");
        press(&mut app, KeyCode::Enter);
        assert_eq!(opened(&app), Some(id(2)));
        let queued = Task {
            previous_state: Some(TaskState::Dropped),
            ..task(2, TaskState::Queued, "waits", 0)
        };
        decide(&mut app, "T", &queued, false);
        assert!(app.closed.is_none() && app.details.is_none());
        let expected = if others { 3 } else { 2 };
        assert_eq!(app.spaces.shown().selected, Some(id(expected)));
    }
}

#[test]
fn what_only_changes_the_task_leaves_its_details_open() {
    let mut app = details_of_2(TaskState::Queued);
    let queued = task(2, TaskState::Queued, "waits", 0);
    type_keys(&mut app, "C");
    press(&mut app, KeyCode::Right);
    decide(&mut app, "", &queued, true);
    assert_eq!(opened(&app), Some(id(2)));
    let stays = [
        Action::Change,
        Action::Prompt,
        Action::NoResume,
        Action::HoldMerge,
        Action::LetNookMerge,
    ];
    let mut all = Action::ALL.to_vec();
    all.retain(|action| !action.ends_the_turn());
    assert_eq!(all, stays);
}

#[test]
fn an_action_that_failed_leaves_the_details_open() {
    for is_closed in [false, true] {
        let mut app = details_of_2(TaskState::Running);
        type_keys(&mut app, "s");
        press(&mut app, KeyCode::Enter);
        let (form, purpose, _) = only_request(&mut app);
        if is_closed {
            press(&mut app, KeyCode::Esc);
        }
        let project = app.spaces.shown().project.clone();
        let error = Err("it has ended".to_owned());
        app.answered(answers::done(form, project, purpose, error));
        assert_eq!(opened(&app), Some(id(2)));
        assert_eq!(app.form.is_none(), is_closed);
        assert_eq!(app.spaces.shown().selected, Some(id(2)));
    }
}

#[test]
fn without_another_task_that_needs_the_user_the_same_one_stays_chosen() {
    let mut app = app(
        Scheme::Plain,
        vec![
            task(1, TaskState::Running, "why", 1),
            task(2, TaskState::Running, "why", 1),
        ],
    );
    render(&mut app, 120, 34);
    app.spaces.shown_mut().select(id(1));
    press(&mut app, KeyCode::Enter);
    decide(
        &mut app,
        "s",
        &task(1, TaskState::Error, "stopped", 0),
        false,
    );
    assert_eq!(opened(&app), None);
    assert_eq!(app.spaces.shown().selected, Some(id(1)));
}

#[test]
fn a_late_answer_closes_only_the_details_that_it_is_about() {
    let late = |since: &dyn Fn(&mut App)| {
        let mut app = details_of_2(TaskState::Running);
        type_keys(&mut app, "s");
        press(&mut app, KeyCode::Enter);
        let sent = only_request(&mut app);
        press(&mut app, KeyCode::Esc);
        since(&mut app);
        let before = (opened(&app), app.spaces.shown().selected);
        done(&mut app, sent, task(2, TaskState::Error, "why", 0).into());
        let now = (opened(&app), app.spaces.shown().selected);
        assert!(now == before || now == (None, Some(id(3))), "{now:?}");
        now == before
    };
    assert!(!late(&|_| {}), "nothing was done since");
    assert!(late(&|app| press(app, KeyCode::Tab)), "another task");
    assert!(late(&|app| type_keys(app, "n")), "a dialog");
    assert!(late(&|app| type_keys(app, ":")), "a field");
    assert!(late(&|app| type_keys(app, "?")), "the help");
    assert!(late(&|app| app.open_talk(id(2))), "a conversation");
    let again = |app: &mut App| {
        press(app, KeyCode::Esc);
        press(app, KeyCode::Enter);
    };
    assert!(late(&again), "opened again");
    assert!(late(&|app| press(app, KeyCode::Esc)), "the board");
    let scroll = |app: &mut App| mouse(app, MouseEventKind::ScrollDown, (60, 20));
    for reads in [
        &|app: &mut App| press(app, KeyCode::Down),
        &scroll as &dyn Fn(&mut App),
    ] {
        assert!(late(reads), "the same details, which the user reads");
    }
    let moves = |app: &mut App| mouse(app, MouseEventKind::Moved, (60, 20));
    assert!(!late(&moves), "the mouse only moved");
}

/// What the user typed to the agent once approved another task.
#[test]
fn a_late_answer_does_not_take_the_keys_from_the_agent() {
    let mut app = details_of_2(TaskState::Running);
    app.open_talk(id(2));
    render(&mut app, 120, 34);
    tell(
        &mut app,
        What::Message(Response::SessionResized(TerminalSize::DEFAULT)),
    );
    press(&mut app, control('g'));
    type_keys(&mut app, "s\n");
    let sent = only_request(&mut app);
    press(&mut app, KeyCode::Esc);
    for types in [false, true] {
        let mut app = app.clone();
        if types {
            type_keys(&mut app, "i");
        }
        done(
            &mut app,
            sent.clone(),
            task(2, TaskState::Error, "why", 0).into(),
        );
        assert_eq!(opened(&app), Some(id(2)));
        assert_eq!(app.spaces.shown().selected, Some(id(2)));
        assert!(app.talk.is_some());
        assert!(screen(&mut app, (120, 34)).contains("Stopped task 2"));
        if !types {
            type_keys(&mut app, "i");
        }
        app.to_session.clear();
        type_keys(&mut app, "a fix\n");
        assert_eq!(app.to_session.len(), 6, "all of it goes to the agent");
        nothing_sent(&mut app);
    }
}

#[test]
fn a_command_does_the_same_as_the_key() {
    for (key, state) in DIALOGS {
        let name = match key {
            'n' => "new",
            'I' => "issue",
            key => Action::of_key(action_with(key), None).unwrap().name(),
        };
        let mut by_key = board(state, (120, 34));
        press(&mut by_key, KeyCode::Char(key));
        let mut by_command = board(state, (120, 34));
        type_keys(&mut by_command, &format!(":{name}"));
        press(&mut by_command, KeyCode::Enter);

        let shown = screen(&mut by_command, (120, 34));
        assert_eq!(shown, screen(&mut by_key, (120, 34)), "{name}");
        assert!(by_command.form.is_some(), "{name}");
    }
}

#[test]
fn a_command_can_bring_its_text() {
    let mut app = board(TaskState::NeedsReview, (120, 34));
    type_keys(&mut app, ":reject　Too slow");
    press(&mut app, KeyCode::Enter);
    let Request::DecideTask { verdict, .. } = only_request(&mut app).2 else {
        panic!("another request");
    };
    let reason = "Too slow".to_owned();
    assert_eq!(verdict, Verdict::Rejected { reason });

    let mut app = board(TaskState::NeedsReview, (120, 34));
    type_keys(&mut app, ":new Fix it");
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);
    assert!(screen(&mut app, (120, 34)).contains("Fix it"));

    let mut app = board(TaskState::Running, (120, 34));
    type_keys(&mut app, ":stop 3");
    press(&mut app, KeyCode::Enter);
    assert!(app.form.is_none());
    assert!(matches!(app.bottom, Bottom::Wrong(_)));
}

#[test]
fn text_that_came_with_a_command_is_kept_after_a_click_outside() {
    for command in [":new", ":approve", ":resume", ":retry"] {
        let state = if command == ":retry" {
            TaskState::Failed
        } else {
            TaskState::NeedsReview
        };
        let mut app = board(state, (120, 34));
        type_keys(&mut app, &format!("{command} keep me"));
        press(&mut app, KeyCode::Enter);
        render(&mut app, 120, 34);
        click(&mut app, (0, 0));
        assert!(screen(&mut app, (120, 34)).contains("keep me"), "{command}");
    }
    // Also while the daemon is asked, because it can refuse.
    let mut app = board(TaskState::NeedsReview, (120, 34));
    type_keys(&mut app, ":reject keep me");
    press(&mut app, KeyCode::Enter);
    render(&mut app, 120, 34);
    click(&mut app, (0, 0));
    assert!(screen(&mut app, (120, 34)).contains("keep me"));
}

#[test]
fn a_command_is_not_about_a_task_that_was_chosen_while_it_was_typed() {
    let mut app = board(TaskState::NeedsReview, (120, 34));
    type_keys(&mut app, ":reject Too slow");
    put(&mut app, task(1, TaskState::Cleaned, "gone", 0));
    assert_ne!(app.spaces.shown().selected, Some(id(1)));
    press(&mut app, KeyCode::Enter);
    nothing_sent(&mut app);
    assert!(matches!(app.bottom, Bottom::Wrong(_)));

    for name in ["talk", "issue"] {
        let mut app = board(TaskState::NeedsReview, (120, 34));
        type_keys(&mut app, &format!(":{name}"));
        put(&mut app, task(1, TaskState::Cleaned, "gone", 0));
        press(&mut app, KeyCode::Enter);
        assert!(app.form.is_none() && app.talk.is_none(), "{name}");
        assert!(app.asks.is_empty(), "{name}: {:?}", app.asks);
        let why =
            format!("Another task was chosen meanwhile. Nothing happened. Type :{name} again.");
        assert_eq!(app.bottom, Bottom::Wrong(why));
    }
}

#[test]
fn a_retry_of_a_task_without_a_prompt_needs_none() {
    for previous_state in [None, Some(TaskState::NeedsReview)] {
        let mut overview = task(1, TaskState::Failed, "no", 1);
        overview.prompt = None;
        overview.previous_state = previous_state;
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, 120, 34);
        type_keys(&mut app, "T");
        press(&mut app, KeyCode::Enter);
        let request = only_request(&mut app).2;
        assert!(matches!(request, Request::RetryTask { prompt: None, .. }));
    }
}

#[test]
fn a_retry_after_a_rejection_adds_the_reason() {
    let mut overview = task(1, TaskState::Failed, "too slow", 1);
    overview.previous_state = Some(TaskState::NeedsReview);
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, 120, 34);
    type_keys(&mut app, "T!");
    press(&mut app, KeyCode::Enter);
    match only_request(&mut app).2 {
        Request::RetryTask { prompt, .. } => {
            let added = "The last attempt was rejected: too slow!";
            assert_eq!(prompt.as_deref(), Some(added));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn dropping_a_rejected_task_does_not_repeat_the_rejection() {
    let mut overview = task(1, TaskState::Failed, "too slow", 1);
    overview.previous_state = Some(TaskState::NeedsReview);
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, 120, 34);
    type_keys(&mut app, "D");
    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains("Drop task 1?"), "{shown}");
    assert!(!shown.contains("The last attempt was rejected"), "{shown}");

    press(&mut app, KeyCode::Enter);
    match only_request(&mut app).2 {
        Request::DropTask { note, .. } => assert_eq!(note, None),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_retry_after_a_usage_limit_says_when_it_ends_and_that_the_changes_are_there() {
    let hours = Duration::from_hours;
    let warning = "The usage limit ends 11:00. A run before that stops again.";
    let over = "The usage limit is not reached anymore, so the agent can go on.";
    for (after, says, not) in [(hours(2), warning, over), (hours(3), over, warning)] {
        let stopped = at_limit(1, LimitKind::FiveHours, hours(3));
        let mut app = app(Scheme::Plain, vec![stopped]);
        render(&mut app, 80, 24);
        type_keys(&mut app, "T");
        let terminal = render_at(&mut app, now() + after, (80, 24));
        let shown = text(terminal.backend().buffer());
        assert!(shown.contains(says) && !shown.contains(not), "{shown}");

        press(&mut app, KeyCode::Enter);
        match only_request(&mut app).2 {
            Request::RetryTask { prompt, .. } => {
                assert_eq!(prompt.as_deref(), Some(nook_protocol::retry::AFTER_LIMIT));
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn with_several_accounts_a_resume_and_a_retry_say_whose_limit_it_is() {
    let default = nook_protocol::config::Kind::of_template().into();
    let hours = Duration::from_hours;
    let other = "The usage limit of default ends 11:00, and a resume before that stops again. \
                 A new conversation uses work.";
    let same = "The usage limit of default ends 11:00. A run before that stops again, unless \
                it is a new conversation and you choose another account with u.";
    let one = "The usage limit ends 11:00. A run before that stops again.";
    let over = "The usage limit is not reached anymore, so the agent can go on.";
    let decided = "The usage limit ends 11:00. A run before that stops again, also in a new \
                   conversation, because A_KEY decides about the login.";
    let named = "The usage limit of work ends 11:00. A new conversation uses the login that \
                 A_KEY names.";
    let overridden = |mut accounts: nook_protocol::account::AccountList| {
        accounts.overrides.push(nook_protocol::account::Override {
            kind: nook_protocol::config::Kind::of_template(),
            variable: "A_KEY".to_owned(),
            projects: None,
            is_from_shell: true,
        });
        accounts
    };
    let none = None;
    for (accounts, own, after, says) in [
        (with_work(work()), none, hours(0), other),
        (with_work(default), none, hours(0), same),
        (no_added_account(), none, hours(0), one),
        (with_work(work()), none, hours(3), over),
        (overridden(with_work(work())), none, hours(0), decided),
        (overridden(with_work(work())), work().id, hours(0), named),
        // Without a choice, there is nothing to decide in place of.
        (overridden(no_added_account()), none, hours(0), one),
    ] {
        for key in ["t", "T"] {
            let mut stopped = at_limit(1, LimitKind::FiveHours, hours(3));
            stopped.stopped_at_limit.as_mut().unwrap().account = own;
            let mut app = app(Scheme::Plain, vec![stopped]);
            app.here().accounts = accounts.clone();
            render(&mut app, 80, 24);
            type_keys(&mut app, key);
            if key == "t" {
                give_resume(&mut app, None);
            }
            let terminal = render_at(&mut app, now() + after, (80, 24));
            let shown = text(terminal.backend().buffer());
            let inside = shown.lines().filter_map(|line| line.split('│').nth(1));
            let words: Vec<&str> = inside.flat_map(str::split_whitespace).collect();
            assert!(words.join(" ").contains(says), "{says}\n{shown}");
        }
    }
}

#[test]
fn only_a_retry_after_a_usage_limit_says_something_about_it() {
    let failed = task(1, TaskState::Error, "the agent exited with code 1", 1);
    let stopped = at_limit(1, LimitKind::FiveHours, Duration::from_hours(3));
    for (overview, key) in [(failed, "T"), (stopped, "D")] {
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, 120, 34);
        type_keys(&mut app, key);
        let form = app.form.take().unwrap();
        assert_eq!(form.first, "");
        app.form = Some(form);
        let shown = screen(&mut app, (120, 34));
        assert!(!shown.contains("The usage limit"), "{shown}");
    }
}

#[test]
fn the_dialog_for_a_retry_says_what_the_agent_gets_with_and_without_a_text() {
    for (prompt, without) in [
        (Some("Fix it"), "An empty field gives it the first prompt"),
        (None, "With an empty field, you talk on the terminal."),
    ] {
        let mut overview = task(1, TaskState::Failed, "no", 1);
        overview.prompt = prompt.map(str::to_owned);
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, 80, 24);
        type_keys(&mut app, "T");
        let shown = screen(&mut app, (80, 24));
        for says in [
            "What the agent changed so far is kept.",
            "A new conversation starts, so it remembers nothing.",
            "It gets what you asked before, then what you write.",
            without,
        ] {
            assert!(shown.contains(says), "{says}\n{shown}");
        }
    }
}

#[test]
fn taking_back_the_question_about_leaving_keeps_the_dialog() {
    let mut app = board(TaskState::NeedsReview, (120, 34));
    type_keys(&mut app, "nkeep me");
    let leave = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    app.event(Event::Key(leave));
    press(&mut app, KeyCode::Esc);
    assert!(screen(&mut app, (120, 34)).contains("keep me"));
    press(&mut app, KeyCode::Esc);
    assert!(app.form.is_none());
}

#[test]
fn an_enter_that_is_held_does_not_confirm() {
    let mut app = board(TaskState::Running, (120, 34));
    type_keys(&mut app, ":stop");
    press(&mut app, KeyCode::Enter);
    let mut held = KeyEvent::from(KeyCode::Enter);
    held.kind = KeyEventKind::Repeat;
    app.event(Event::Key(held));
    nothing_sent(&mut app);
    assert!(app.form.is_some());
}

#[test]
fn an_answer_waits_until_another_dialog_is_closed() {
    let mut app = board(TaskState::Running, (120, 34));
    press(&mut app, KeyCode::Char('s'));
    press(&mut app, KeyCode::Enter);
    let (form, purpose, _) = only_request(&mut app);
    press(&mut app, KeyCode::Esc);
    type_keys(&mut app, "nabc");
    app.answered(answers::done(
        form,
        app.spaces.shown().project.clone(),
        purpose,
        Err("it has ended".to_owned()),
    ));
    type_keys(&mut app, "def");
    press(&mut app, KeyCode::Esc);
    let expected = "Task 1 was not stopped: it has ended".to_owned();
    assert_eq!(app.bottom, Bottom::Wrong(expected));
}

#[test]
fn a_retry_that_waits_is_not_said_to_have_never_run() {
    let mut waiting = task(1, TaskState::Queued, "waits", 1);
    for (previous, title) in [
        (None, "Cancel task 1?"),
        (Some(TaskState::Failed), "Drop task 1?"),
    ] {
        waiting.previous_state = previous;
        waiting.runs = 1 + u32::from(previous.is_some());
        let mut app = app(Scheme::Plain, vec![waiting.clone()]);
        render(&mut app, 120, 34);
        press(&mut app, KeyCode::Char('D'));
        let shown = screen(&mut app, (120, 34));
        assert!(shown.contains(title), "{shown}");
        let removes = shown.contains("The worktree is removed.");
        assert_eq!(removes, previous.is_some(), "{shown}");
    }
}

#[test]
fn a_dialog_on_a_screen_of_any_size_does_not_panic() {
    let (overview, results) = several_signals();
    for (width, height) in [(1, 1), (10, 5), (30, 8), (80, 12), (300, 100)] {
        for key in ['n', 'a', 'r', 'c', 'D', ' '] {
            let mut app = app(Scheme::Dark, vec![overview.clone()]);
            render(&mut app, width, height);
            press(&mut app, KeyCode::Char(key));
            give_results(&mut app, results.clone());
            render(&mut app, width, height);
            press(&mut app, KeyCode::Enter);
            render(&mut app, width, height);
        }
    }
}

fn dialog(name: &str, size: (u16, u16)) -> App {
    let mut all = dialogs();
    let at = all.iter().position(|(it, _)| *it == name);
    let mut app = all.remove(at.expect("a dialog of that name")).1(size);
    render(&mut app, size.0, size.1);
    app
}

#[track_caller]
fn place_of(app: &mut App, size: (u16, u16), text: &str) -> (u16, u16) {
    let shown = screen(app, size);
    let rows = shown.lines().zip(0..);
    let mut found = rows.filter_map(|(row, y)| Some((row.find(text)?, y)));
    let (at, y) = found.next().unwrap_or_else(|| panic!("{text}: {shown}"));
    let x = crate::text::width(&shown.lines().nth(usize::from(y)).unwrap()[..at]);
    (u16::try_from(x).unwrap(), y)
}

fn asked_all(app: &mut App) -> Vec<(u64, Asked)> {
    app.asks.drain(..).map(answers::asked).collect()
}

#[test]
fn what_came_again_from_github_or_the_daemon_is_not_sent_before_it_was_drawn() {
    let size = (120, 34);
    for name in ["pull-request", "merge", "fix", "issue", "resume"] {
        let mut app = dialog(name, size);
        press(&mut app, KeyCode::Enter);
        answers::refuse_last(&mut app, "it is not done");
        // It asks again, and the answer comes before the dialog was drawn.
        let (form, again) = asked_all(&mut app).pop().expect("it asks again");
        app.answered(answers::granted(&app, form, again));
        press(&mut app, KeyCode::Enter);
        assert_eq!(asked_all(&mut app), [], "{name}");
        assert!(
            app.form.as_ref().is_some_and(|form| !form.sending),
            "{name}"
        );

        render(&mut app, size.0, size.1);
        press(&mut app, KeyCode::Enter);
        let sent = asked_all(&mut app);
        assert!(matches!(sent[..], [(_, Asked::Do(..))]), "{name}: {sent:?}");
    }
}

#[test]
fn nothing_that_the_user_does_changes_a_dialog_while_the_daemon_has_not_answered() {
    let size = (120, 34);
    let rows = [
        ("new-task-text", "Talk with the agent"),
        ("pull-request", "Open it as a draft"),
        ("merge", "Squash"),
        ("add-project-path", "~/work/x"),
        ("add-project", "~/blog/api"),
    ];
    for (name, row) in rows {
        let mut app = dialog(name, size);
        let row = place_of(&mut app, size, row);
        press(&mut app, KeyCode::Enter);
        let sent = asked_all(&mut app);
        assert_eq!(sent.len(), 1, "{name}: {sent:?}");
        let before = screen(&mut app, size);

        app.event(Event::Paste("pasted".to_owned()));
        type_keys(&mut app, "typed");
        click(&mut app, row);
        if app.has_dialog_text() {
            // Beside it, which would close it without a text.
            click(&mut app, (0, size.1 - 1));
        }
        press(&mut app, KeyCode::Enter);

        assert_eq!(screen(&mut app, size), before, "{name}");
        assert_eq!(asked_all(&mut app), [], "{name}");
        if name.starts_with("add-project") {
            // What is sent once the daemon has refused is still what was chosen.
            let (form, asked) = sent.into_iter().next().unwrap();
            let chosen = format!("{asked:?}");
            app.answered(answers::refused(form, asked, "no"));
            press(&mut app, KeyCode::Enter);
            let again = asked_all(&mut app);
            assert!(
                matches!(&again[..], [(_, it)] if format!("{it:?}") == chosen),
                "{name}: {again:?}"
            );
        }
    }
}

#[test]
fn an_answer_for_a_dialog_that_was_closed_changes_nothing_in_the_one_that_is_open() {
    let size = (120, 34);
    for (name, key) in [
        ("new-task-asking", "n"),
        ("pull-request-asking", "p"),
        ("merge-asking", "m"),
        ("fix-asking", "f"),
        ("resume-asking", "t"),
        ("issue-asking", "I"),
        ("new-task-issues", "n\u{14}"),
        ("add-project-asking", "n"),
        ("stop", "s"),
        ("rename-project", "e"),
    ] {
        let mut app = dialog(name, size);
        if name == "new-task-issues" {
            // It asks for the issues again.
            app.form.as_mut().unwrap().picker.listing = None;
            app.event(Event::Key(control('t')));
            app.event(Event::Key(control('t')));
        }
        if matches!(name, "stop" | "rename-project") {
            type_keys(&mut app, " 2");
            press(&mut app, KeyCode::Enter);
        }
        let earlier = asked_all(&mut app);
        assert!(!earlier.is_empty(), "{name}");
        press(&mut app, KeyCode::Esc);
        for key in key.chars() {
            match key {
                '\u{14}' => app.event(Event::Key(control('t'))),
                key => press(&mut app, KeyCode::Char(key)),
            }
        }
        app.asks.clear();
        let before = screen(&mut app, size);
        assert!(app.has_dialog(), "{name}");

        for (form, asked) in earlier {
            app.answered(answers::granted(&app, form, asked));
        }
        assert_eq!(screen(&mut app, size), before, "{name}");
        assert!(app.has_dialog(), "{name}");
    }
}

#[test]
fn a_project_is_not_removed_while_the_daemon_runs_another_version() {
    let size = (120, 34);
    let mut app = dialog("remove-project", size);
    app.spaces.shown_mut().link = Link::OtherVersion;
    press(&mut app, KeyCode::Enter);
    assert_eq!(asked_all(&mut app), []);
    assert!(screen(&mut app, size).contains("The daemon runs another version"));
}

#[test]
fn an_answer_of_another_kind_than_was_asked_for_is_said_as_an_error() {
    let size = (120, 34);
    let mut app = dialog("pull-request-asking", size);
    let (form, _) = asked_all(&mut app).pop().expect("the plan is asked for");
    app.answered(answers::merge_plan(form, Ok(merge_plan())));
    let shown = screen(&mut app, size);
    assert!(
        shown.contains("The daemon gave an unexpected answer"),
        "{shown}"
    );
    press(&mut app, KeyCode::Enter);
    assert_eq!(requests(&mut app), []);

    let mut app = dialog("pull-request", size);
    press(&mut app, KeyCode::Esc);
    for got in [
        Got::Nothing,
        Got::Response(Response::RefreshRequested),
        Got::Response(Response::Accounts(no_added_account())),
    ] {
        app.answered(Answer {
            then: Then::Tried,
            got: Ok(got),
        });
        assert!(!matches!(app.bottom, Bottom::Wrong(_)), "{:?}", app.bottom);
    }
    app.answered(Answer {
        then: Then::Tried,
        got: Ok(Got::Repositories(Vec::new())),
    });
    let Bottom::Wrong(said) = &app.bottom else {
        panic!("{:?}", app.bottom);
    };
    assert!(
        said.starts_with("nook got another answer than it asked for"),
        "{said}"
    );
}
