use std::time::Duration;

use gpui::{TestAppContext, VisualTestContext};
use nook_app_model::nook_protocol::chat::{ChatNow, Entry, EntryKind, Turn};
use nook_app_model::nook_protocol::lead::LeadOf;
use nook_app_model::nook_protocol::project::group::ProjectGroup;
use nook_app_model::nook_protocol::protocol::Response;
use nook_app_model::{LeadKey, MachineId, Scope};

use super::*;
use crate::fake::{Fake, key, until, window};
use crate::settings::tests::with_file;
use crate::shell::Shell;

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
            talk.filter(|talk| talk.read(cx).stand.phase == Phase::Open)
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
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    let _home = with_file("[keys.talk]\napprove = \"enter\"\n", cx);
    cx.update(|window, cx| open(key(1), window, cx));
    cx.run_until_parked();
    let is_in = |phase, cx: &mut VisualTestContext| {
        shell.read_with(cx, |shell, cx| {
            let talk = shell.front::<Talk>();
            talk.is_some_and(|talk| talk.read(cx).stand.phase == phase)
        })
    };
    until(cx, |cx| is_in(Phase::Open, cx));
    fake.end_agents();
    until(cx, |cx| is_in(Phase::Ended, cx));
    // What was typed before the end does not decide.
    cx.executor().advance_clock(Duration::from_secs(2));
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
        talk.read_with(cx, |talk, _| talk.stand.phase == Phase::Ended)
    });
    talk.read_with(cx, |talk, _| {
        assert_eq!(talk.stand.name, "Shop");
        let why = talk.stand.why.as_ref().unwrap();
        assert!(why.starts_with("The group Shop was removed"), "{why}");
        assert!(talk.can_clear().is_none());
    });
}

#[gpui::test]
fn a_lead_says_that_it_does_not_know_a_change_of_its_group(cx: &mut TestAppContext) {
    let fake = Fake::new();
    fake.state().groups = vec![shop(&["app"])];
    let (shell, _files, cx) = window(&fake, cx);
    let talk = with_lead_of_shop(&shell, cx);
    let behind = |cx: &mut VisualTestContext| talk.read_with(cx, |it, _| it.stand.behind.clone());
    assert_eq!(behind(cx), None);

    fake.regroup(vec![shop(&["app", "web"])]);
    until(cx, |cx| behind(cx).is_some());
    let says = behind(cx).unwrap();
    assert!(says.starts_with("The lead was started with App."), "{says}");

    fake.regroup(Vec::new());
    until(cx, |cx| {
        talk.read_with(cx, |talk, _| talk.stand.phase == Phase::Ended)
    });
    assert_eq!(behind(cx), None);
}

fn said(from: u64, texts: &[&str], has_earlier: bool) -> Response {
    let entries = texts.iter().zip(from..).map(|(text, number)| Entry {
        number,
        at: None,
        what: EntryKind::Agent {
            text: (*text).to_owned(),
        },
    });
    Response::ChatEntries {
        from,
        entries: entries.collect(),
        has_earlier,
    }
}

fn with_chat() -> Fake {
    let fake = Fake::new();
    let now = ChatNow {
        recording: String::new(),
        turn: Turn::Ready,
        has_unsent_text: false,
    };
    fake.state().chat = vec![said(0, &["One", "Two"], true), Response::ChatNow(now)];
    fake
}

/// The conversation with the agent of the first task, once `is_so`.
fn open_when(
    shell: &Entity<Shell>,
    is_so: impl Fn(&Talk, &App) -> bool,
    cx: &mut VisualTestContext,
) -> Entity<Talk> {
    cx.update(|window, cx| open(key(1), window, cx));
    let front = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |shell, cx| {
            let talk = shell.front::<Talk>();
            talk.filter(|talk| is_so(talk.read(cx), cx))
        })
    };
    until(cx, |cx| front(cx).is_some());
    front(cx).unwrap()
}

#[gpui::test]
fn a_chat_sends_what_is_written_and_the_next_conversation_is_one_too(cx: &mut TestAppContext) {
    let fake = with_chat();
    let (shell, _files, cx) = window(&fake, cx);
    let talk = open_when(&shell, |talk, _| talk.stand.has_chat, cx);
    let in_chat = |talk: &Talk, cx: &App| {
        { talk.stand.chat.as_ref() }.is_some_and(|it| it.field.can_send)
            && talk.chat.read(cx).count() == 2
    };
    talk.update_in(cx, |talk, window, cx| talk.show(View::Chat, window, cx));
    until(cx, |cx| talk.read_with(cx, in_chat));

    fake.state().holds = Some("say");
    cx.simulate_input("Go on");
    cx.simulate_keystrokes("enter");
    until(cx, |_| fake.count("say Go on") == 1);
    // What is written meanwhile is for the next one.
    cx.simulate_input(" Later");
    fake.state().holds = None;
    let written = |talk: &Talk, cx: &App| talk.chat.read(cx).written(cx).to_owned();
    until(cx, |cx| talk.read_with(cx, written) == " Later");

    cx.update(close);
    cx.run_until_parked();
    let talk = open_when(&shell, in_chat, cx);
    assert_eq!(talk.read_with(cx, written), " Later");
    assert_eq!(fake.count("say Go on"), 1);

    talk.update_in(cx, |talk, window, cx| talk.show(View::Terminal, window, cx));
    cx.update(close);
    cx.run_until_parked();
    let talk = open_when(&shell, |talk, _| talk.stand.has_chat, cx);
    talk.read_with(cx, |talk, _| assert_eq!(talk.stand.view, View::Terminal));
}

#[gpui::test]
fn who_presses_something_in_the_chat_goes_on_writing(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&with_chat(), cx);
    let talk = open_when(&shell, |talk, _| talk.stand.has_chat, cx);
    talk.update_in(cx, |talk, window, cx| talk.show(View::Chat, window, cx));
    until(cx, |cx| {
        talk.read_with(cx, |talk, cx| talk.chat.read(cx).count() == 2)
    });

    let size = cx.update(|window, _| window.viewport_size());
    let among_rows = gpui::point(size.width * 0.3, size.height * 0.5);
    cx.simulate_click(among_rows, gpui::Modifiers::none());
    cx.simulate_input("next");
    let written = talk.read_with(cx, |talk, cx| talk.chat.read(cx).written(cx).to_owned());
    assert_eq!(written, "next");
}

/// The rows that were there are others by number once there are earlier ones.
#[gpui::test]
fn what_is_opened_in_a_chat_stays_open_when_earlier_rows_come(cx: &mut TestAppContext) {
    let fake = with_chat();
    let (shell, _files, cx) = window(&fake, cx);
    let talk = open_when(&shell, |talk, _| talk.stand.has_chat, cx);
    talk.update_in(cx, |talk, window, cx| talk.show(View::Chat, window, cx));
    let count = |talk: &Talk, cx: &App| talk.chat.read(cx).count();
    until(cx, |cx| talk.read_with(cx, count) == 2);
    let chat = talk.read_with(cx, |talk, _| talk.chat.clone());
    chat.update(cx, |chat, _| chat.open_row(1));

    fake.say(&said(2, &["Three"], true));
    until(cx, |cx| talk.read_with(cx, count) == 3);
    assert_eq!(chat.read_with(cx, |chat, _| chat.opened()), [1]);
    fake.say(&said(0, &["Zero", "One", "Two", "Three"], false));
    until(cx, |cx| talk.read_with(cx, count) == 4);
    assert_eq!(chat.read_with(cx, |chat, _| chat.opened()), [2]);
    // What was said from there on is another conversation.
    fake.say(&said(1, &["Else"], false));
    until(cx, |cx| talk.read_with(cx, count) == 2);
    assert_eq!(chat.read_with(cx, |chat, _| chat.opened()), [0; 0]);
}
