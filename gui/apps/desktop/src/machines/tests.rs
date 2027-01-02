use std::fs;

use gpui::{Entity, TestAppContext, VisualTestContext};
use nook_app_link::{Host, HostSettings};
use nook_app_model::review::Attempt;
use nook_app_model::{Scope, TaskKey};
use tempfile::TempDir;

use super::*;
use crate::fake::{Fake, key, key_in, until, window};
use crate::open_at::OpenAt;
use crate::shell::{self, Shell};

/// Another Mac with an app that lets devices in.
pub(crate) struct Other {
    pub(crate) fake: Fake,
    pub(crate) host: Host,
    _dir: TempDir,
}

impl Other {
    pub(crate) fn new() -> Self {
        // The path of a socket may not be long.
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let fake = Fake::new();
        fake.state().titles = ["three", "four"];
        let socket = dir.path().join("daemon.sock");
        fake.listen(&socket);
        let files = dir.path().join("devices");
        fs::create_dir(&files).unwrap();
        // The system chooses a port, so that tests do not take those of each other.
        let kept = r#"{"is_on":true,"port":0,"devices":[]}"#;
        fs::write(files.join("devices.json"), kept).unwrap();
        let settings = HostSettings {
            dir: files,
            daemon: socket,
            name: "Studio".to_owned(),
            only_this_computer: true,
        };
        let host = Host::open(settings, || {}).unwrap();
        Self {
            fake,
            host,
            _dir: dir,
        }
    }

    pub(crate) fn link(&self) -> String {
        self.host.make_code().unwrap().link().to_owned()
    }

    /// Without the dialog.
    pub(crate) fn pair(&self, cx: &mut VisualTestContext) -> MachineId {
        let computers = cx.update(|_, cx| computers(cx)).unwrap();
        let invitation = self.link().parse().unwrap();
        id_of(computers.pair(&invitation, "here").unwrap().key)
    }
}

pub(crate) fn turn_to(id: &MachineId, cx: &mut VisualTestContext) {
    let id = id.clone();
    cx.update(|window, cx| {
        shell::with(window, cx, move |shell, window, cx| {
            shell.turn_to_machine(&id, window, cx);
        });
    });
    cx.run_until_parked();
}

/// The machine that is shown, and the title of a task of it once that is known.
pub(crate) fn shows(cx: &mut VisualTestContext) -> (MachineId, Option<String>) {
    cx.update(|_, cx| {
        let snapshot = Nook::read(cx).snapshot();
        let task = TaskKey {
            machine: snapshot.machine.clone(),
            ..key(1)
        };
        let title = snapshot.task(&task).map(|task| task.title().clone());
        (snapshot.machine.clone(), title)
    })
}

fn on(machine: &MachineId, title: &str) -> (MachineId, Option<String>) {
    (machine.clone(), Some(title.to_owned()))
}

fn place(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> (Scope, Option<TaskKey>) {
    shell.read_with(cx, |it, _| (it.scope().clone(), it.chosen().cloned()))
}

#[gpui::test]
fn the_app_shows_one_machine_at_a_time_and_keeps_what_is_written_about_the_other(
    cx: &mut TestAppContext,
) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    let (here, other) = (MachineId::this_computer(), Other::new());
    assert_eq!(cx.update(|_, cx| all(cx).len()), 1);
    let there = other.pair(cx);
    let names = cx.update(|_, cx| all(cx).into_iter().map(|it| it.name).collect::<Vec<_>>());
    assert_eq!(names, ["This Mac", "Studio"]);

    assert!(cx.update(|_, cx| is_here(cx)));
    let about = Attempt {
        run: 2,
        commit: None,
    };
    cx.update(|_, cx| {
        Nook::of(cx).update(cx, |nook, cx| nook.keep_draft(&key(1), &about, "why", cx));
    });
    shell.update_in(cx, |shell, window, cx| {
        shell.go_to(Scope::Project("web".parse().unwrap()), window, cx);
    });

    turn_to(&there, cx);
    until(cx, |cx| shows(cx) == on(&there, "three"));
    assert!(!cx.update(|_, cx| is_here(cx)));
    assert_eq!(cx.update(|_, cx| name_of(&there, cx)), "Studio");
    // The place was one of the other machine, and so is no task chosen that is not here.
    let (scope, chosen) = place(&shell, cx);
    assert_eq!(scope, Scope::Project("app".parse().unwrap()));
    assert_eq!(chosen.unwrap().machine, there);
    cx.update(|_, cx| {
        let nook = Nook::read(cx);
        assert_eq!(nook.draft(&key(1)), "why");
        // It would be lost at the end of the app.
        assert_eq!(nook.unsent(), Some(&key(1)));
        assert_eq!(OpenAt::now(cx).machine(), Some(&there));
    });

    turn_to(&here, cx);
    until(cx, |cx| shows(cx) == on(&here, "one"));
    cx.update(|_, cx| {
        assert_eq!(Nook::read(cx).draft(&key(1)), "why");
        assert_eq!(OpenAt::now(cx).machine(), None);
    });
}

#[gpui::test]
fn what_is_open_is_about_one_machine(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let there = Other::new();
    let id = there.pair(cx);
    cx.update(|window, cx| shell::open_task(key(1), window, cx));
    cx.run_until_parked();
    turn_to(&id, cx);
    assert!(cx.update(|_, cx| is_here(cx)));
    // So does a notice that was about the other one.
    let of_other = TaskKey {
        machine: id.clone(),
        ..key_in("web", 2)
    };
    cx.update(|window, cx| shell::open_task(of_other.clone(), window, cx));
    cx.run_until_parked();
    assert!(cx.update(|_, cx| is_here(cx)));
    let said = crate::shell::tests::said(&shell, cx);
    assert!(said.starts_with("This is on another machine."), "{said}");

    cx.update(shell::close);
    cx.update(|window, cx| shell::open_task(of_other.clone(), window, cx));
    until(cx, |cx| {
        place(&shell, cx)
            == (
                Scope::Project("web".parse().unwrap()),
                Some(of_other.clone()),
            )
    });
}

#[gpui::test]
fn a_machine_that_is_not_known_is_not_shown(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window(&Fake::new(), cx);
    turn_to(&MachineId("gone".to_owned()), cx);
    assert!(cx.update(|_, cx| is_here(cx)));
}
