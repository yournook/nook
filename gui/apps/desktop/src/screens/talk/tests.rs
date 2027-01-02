use std::time::Duration;

use gpui::{TestAppContext, VisualTestContext};
use nook_app_model::nook_protocol::lead::LeadOf;
use nook_app_model::nook_protocol::project::group::ProjectGroup;
use nook_app_model::nook_protocol::task::TaskState;
use nook_app_model::{LeadKey, MachineId, Scope};

use super::*;
use crate::fake::{Fake, key, until, window};
use crate::settings::tests::with_file;
use crate::shell::Shell;
use crate::shell::tests::said;

fn lead_of(of: LeadOf) -> LeadKey {
    let machine = MachineId::this_computer();
    LeadKey { machine, of }
}

fn shop(projects: &[&str]) -> ProjectGroup {
    ProjectGroup {
        id: "shop".parse().unwrap(),
        name: "Shop".parse().unwrap(),
        projects: projects.iter().map(|it| it.parse().unwrap()).collect(),
    }
}

/// With the lead of the group in front, which answers.
fn with_lead_of_shop(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Entity<Talk> {
    let shop = lead_of(LeadOf::Group("shop".parse().unwrap()));
    cx.update(|window, cx| open_lead(shop, window, cx));
    let open = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |shell, cx| {
            let talk = shell.front::<Talk>();
            talk.filter(|talk| talk.read(cx).phase == Phase::Open)
        })
    };
    until(cx, |cx| open(cx).is_some());
    open(cx).unwrap()
}

#[gpui::test]
fn the_lead_is_that_of_the_project_or_the_group_that_is_shown(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let mut snapshot = cx.update(|_, cx| (**Nook::read(cx).snapshot()).clone());
    snapshot.groups.push(shop(&["app"]));
    let mut leads = |scope: Scope| {
        cx.update(|window, cx| {
            shell.update(cx, |shell: &mut Shell, cx| {
                shell.go_to(scope, window, cx);
                shell.leads(&snapshot)
            })
        })
    };
    let app = lead_of(LeadOf::Project("app".parse().unwrap()));
    assert_eq!(leads(Scope::Project("app".parse().unwrap())), Some(app));
    let shop = lead_of(LeadOf::Group("shop".parse().unwrap()));
    assert_eq!(leads(Scope::Group("shop".parse().unwrap())), Some(shop));
    assert_eq!(leads(Scope::Group("gone".parse().unwrap())), None);
    assert_eq!(leads(Scope::All), None);
}

#[gpui::test]
fn the_lead_of_a_group_is_started_and_cleared_as_that_of_the_group(cx: &mut TestAppContext) {
    let fake = Fake::new();
    fake.state().groups = vec![shop(&["app"])];
    let (shell, _files, cx) = window(&fake, cx);
    let shop = lead_of(LeadOf::Group("shop".parse().unwrap()));
    cx.update(|window, cx| open_lead(shop, window, cx));
    let can_clear = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |shell, cx| {
            let talk = shell.front::<Talk>();
            talk.is_some_and(|talk| talk.read(cx).can_clear().is_some())
        })
    };
    until(cx, can_clear);
    assert_eq!(fake.count(r#"start lead {"group":"shop"}"#), 1);

    cx.dispatch_action(keys::Clear);
    until(cx, |cx| {
        shell.read_with(cx, |shell, _| shell.front::<Clear>().is_some())
    });
    until(cx, |cx| {
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.simulate_keystrokes("cmd-enter");
        fake.count(r#"clear lead {"group":"shop"}"#) > 0
    });
}

/// Once the agent is gone, nobody types to it.
#[gpui::test]
fn the_key_for_typing_can_decide_after_the_conversation(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let _home = with_file("[keys.talk]\napprove = \"enter\"\n", cx);
    cx.update(|window, cx| open(key(1), window, cx));
    cx.run_until_parked();
    let talk = shell.read_with(cx, |shell, _| shell.front::<Talk>().unwrap());
    cx.update(|window, cx| {
        talk.update(cx, |talk, cx| {
            talk.phase = Phase::Ended;
            window.focus(&talk.focus, cx);
        });
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let asks = shell.read_with(cx, |shell, _| shell.front::<decide::Asking>());
    let by = asks.map(|asks| asks.read_with(cx, |asks, _| asks.by));
    assert_eq!(by, Some(Do::Approve));
}

#[gpui::test]
fn how_to_type_names_the_key_in_use(cx: &mut TestAppContext) {
    let fake = Fake::new();
    fake.state().groups = vec![shop(&["app"])];
    let (shell, _files, cx) = window(&fake, cx);
    let talk = with_lead_of_shop(&shell, cx);
    let hint = |cx: &mut VisualTestContext| cx.update(|_, cx| talk.read(cx).how_to_type(cx));
    assert_eq!(hint(cx).as_deref(), Some("enter to type"));
    let text = "[keys.lead]\nopen = \"x\"\n[keys.talk]\nopen = \"y\"\n";
    let _home = with_file(text, cx);
    assert_eq!(hint(cx).as_deref(), Some("x to type"));
}

#[gpui::test]
fn the_lead_of_a_group_that_is_gone_ends_and_says_why_with_its_name(cx: &mut TestAppContext) {
    let fake = Fake::new();
    fake.state().groups = vec![shop(&["app", "web"])];
    let (shell, _files, cx) = window(&fake, cx);
    let talk = with_lead_of_shop(&shell, cx);

    fake.regroup(Vec::new());
    until(cx, |cx| {
        talk.read_with(cx, |talk, _| talk.phase == Phase::Ended)
    });
    talk.read_with(cx, |talk, cx| {
        assert_eq!(talk.name, "Shop");
        let (why, _) = talk.why_it_ended(cx).unwrap();
        assert!(why.starts_with("The group Shop was removed"), "{why}");
        assert!(talk.session.is_none() && talk.can_clear().is_none());
    });

    // The daemon ends the program of the lead only after that.
    let lost = Shown::Lost("the lead is gone".to_owned());
    cx.update(|window, cx| talk.update(cx, |talk, cx| talk.hear(lost, window, cx)));
    assert!(talk.read_with(cx, |talk, _| !talk.is_lost));
}

#[gpui::test]
fn a_lead_says_that_it_does_not_know_a_change_of_its_group(cx: &mut TestAppContext) {
    let fake = Fake::new();
    fake.state().groups = vec![shop(&["app"])];
    let (shell, _files, cx) = window(&fake, cx);
    let talk = with_lead_of_shop(&shell, cx);
    let behind = |cx: &mut VisualTestContext| talk.read_with(cx, Talk::lead_is_behind);
    assert_eq!(behind(cx), None);

    fake.regroup(vec![shop(&["app", "web"])]);
    until(cx, |cx| behind(cx).is_some());
    let says = behind(cx).unwrap();
    assert!(says.starts_with("The lead was started with App."), "{says}");

    cx.update(|window, cx| talk.update(cx, |talk, cx| talk.end(window, cx)));
    assert_eq!(behind(cx), None);
}

/// Opened in front by these keys, and the keys go to it.
fn terminal_by(keys: &str, shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Entity<Talk> {
    // What was typed for a terminal that has just closed goes nowhere.
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.simulate_keystrokes(keys);
    let open = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |shell, cx| {
            let talk = shell.front::<Talk>();
            talk.filter(|talk| {
                let talk = talk.read(cx);
                matches!(talk.whom, Whom::Terminal(_)) && talk.phase == Phase::Open
            })
        })
    };
    until(cx, |cx| open(cx).is_some());
    open(cx).unwrap()
}

fn is_board_in_front(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> bool {
    shell.read_with(cx, |shell, _| shell.is_board_in_front())
}

const OF_TASK: &str = r#"terminal {"project":"app","task":2}"#;
const OF_CLONE: &str = r#"terminal {"project":"app"}"#;

#[gpui::test]
fn the_keys_open_the_terminal_of_the_task_or_the_project_and_close_it(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    for (keys, of, says) in [
        ("! t", OF_TASK, "The terminal of task 2 is closed."),
        ("! p", OF_CLONE, "The terminal of App is closed."),
    ] {
        let _terminal = terminal_by(keys, &shell, cx);
        assert_eq!(fake.count(&format!("open {of}")), 1);
        // The shell gets a letter until the person says that it is for nook.
        cx.simulate_keystrokes("f");
        cx.run_until_parked();
        assert_eq!(fake.count(&format!("close {of}")), 0);
        cx.simulate_keystrokes("ctrl-g f");
        until(cx, |cx| is_board_in_front(&shell, cx));
        assert_eq!(fake.count(&format!("close {of}")), 1);
        until(cx, |cx| said(&shell, cx) == says);
    }
}

#[gpui::test]
fn a_terminal_goes_on_behind_its_window_and_closes_it_with_its_shell(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    terminal_by("! t", &shell, cx);
    cx.simulate_keystrokes("ctrl-g escape");
    until(cx, |cx| is_board_in_front(&shell, cx));
    assert_eq!(fake.count(&format!("close {OF_TASK}")), 0);

    let terminal = terminal_by("! t", &shell, cx);
    cx.update(|window, cx| {
        terminal.update(cx, |talk, cx| talk.hear(Shown::Ended, window, cx));
    });
    until(cx, |cx| is_board_in_front(&shell, cx));
    until(cx, |cx| {
        said(&shell, cx) == "The terminal of task 2 is closed."
    });
    let opened = fake.count(&format!("open {OF_TASK}"));
    assert_eq!(opened, 2, "it is not opened anew");
}

#[gpui::test]
fn a_task_without_a_worktree_says_why_it_has_no_terminal(cx: &mut TestAppContext) {
    let fake = Fake::new();
    fake.state().phase = TaskState::Merged;
    let (shell, _files, cx) = window(&fake, cx);
    cx.update(|window, cx| open_terminal_of_task(&key(1), window, cx));
    until(cx, |cx| said(&shell, cx).starts_with("Task 1 is closed"));
    assert!(is_board_in_front(&shell, cx));
}
