use std::time::Duration;

use gpui::{TestAppContext, VisualTestContext};
use nook_app_model::nook_protocol::project::group::ProjectGroup;
use nook_app_model::{LeadKey, MachineId, Scope};

use super::*;
use crate::fake::{Fake, until, window};
use crate::shell::Shell;

fn lead_of(of: LeadOf) -> LeadKey {
    let machine = MachineId::this_computer();
    LeadKey { machine, of }
}

#[gpui::test]
fn the_lead_is_that_of_the_project_or_the_group_that_is_shown(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let mut snapshot = cx.update(|_, cx| (**Nook::read(cx).snapshot()).clone());
    snapshot.groups.push(ProjectGroup {
        id: "shop".parse().unwrap(),
        name: "shop".parse().unwrap(),
        projects: vec!["app".parse().unwrap()],
    });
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
