use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use gpui::{Entity, TestAppContext, VisualTestContext, WindowVisibility};
use nook_app_model::nook_protocol::task::TaskState;

use super::*;
use crate::fake::{Fake, key, key_in, until, window, window_at};
use crate::nook::Nook;

fn args(args: &[&str]) -> Option<OpenAt> {
    OpenAt::read(args.iter().map(|arg| (*arg).to_owned()))
}

fn at(scope: Scope, task: Option<TaskKey>) -> OpenAt {
    let (project, group) = match scope {
        Scope::Project(name) => (Some(name), None),
        Scope::Group(id) => (None, Some(id)),
        Scope::All => (None, None),
    };
    OpenAt {
        project,
        group,
        task,
        ..OpenAt::default()
    }
}

fn web() -> Scope {
    Scope::Project("web".parse().unwrap())
}

#[test]
fn only_what_a_version_understands_of_the_arguments_counts() {
    assert_eq!(args(&["nook"]), None);
    assert_eq!(args(&["nook", "--open-at"]), None);
    assert_eq!(args(&["nook", "--open-at", "nonsense"]), None);
    assert_eq!(args(&["nook", "--open-at", "{}"]), Some(OpenAt::default()));
    let known = args(&["nook", "--open-at", r#"{"project":"web","later":1}"#]).unwrap();
    assert_eq!(known.scope(), web());
    let group = args(&["nook", "--open-at", r#"{"group":"shop"}"#]).unwrap();
    assert_eq!(group.scope(), Scope::Group("shop".parse().unwrap()));
}

#[test]
fn only_a_program_in_an_app_has_a_bundle() {
    let bundle = Path::new("/Applications/nook.app");
    assert_eq!(bundle_of(&bundle.join("Contents/MacOS/nook")), Some(bundle));
    for other in ["/target/debug/nook", "/a/b/c/nook", "nook"] {
        assert_eq!(bundle_of(Path::new(other)), None, "{other}");
    }
}

#[test]
fn the_next_app_is_opened_after_the_end_of_this_one() {
    let dir = tempfile::tempdir().unwrap();
    let (open, said) = (dir.path().join("open"), dir.path().join("said"));
    let mut app = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let script = format!(
        "#!/bin/sh\nkill -0 {} 2>/dev/null && echo early > {said:?}\nprintf '%s\\n' \"$@\" >> {said:?}\n",
        app.id()
    );
    fs::write(&open, script).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o755)).unwrap();
    let bundle = Path::new("/Applications/the nook.app");
    for (is_hidden, is_behind, first) in [
        (false, false, None),
        (true, false, Some("-g")),
        (false, true, Some("-g")),
    ] {
        let at = OpenAt {
            is_hidden,
            is_behind,
            ..at(web(), Some(key_in("web", 2)))
        };
        let mut opener = at.opener(app.id(), &open, bundle).unwrap().spawn().unwrap();
        // The end of what it reads is the end of `cat`.
        drop(app.stdin.take());
        app.wait().unwrap();
        assert!(opener.wait().unwrap().success());

        let said_now = fs::read_to_string(&said).unwrap();
        fs::remove_file(&said).unwrap();
        let mut words = said_now.lines();
        if let Some(first) = first {
            assert_eq!(words.next(), Some(first));
        }
        assert_eq!(words.next(), bundle.to_str());
        assert_eq!(words.next(), Some("--args"));
        assert_eq!(OpenAt::read(words.map(str::to_owned)), Some(at));
    }
}

fn is_at(shell: &Entity<Shell>, scope: &Scope, task: &TaskKey, cx: &mut VisualTestContext) -> bool {
    shell.read_with(cx, |shell, _| {
        shell.scope() == scope && shell.chosen() == Some(task)
    })
}

#[gpui::test]
fn the_app_goes_on_at_the_same_project_and_task(cx: &mut TestAppContext) {
    let task = key_in("web", 2);
    let (shell, _files, cx) = window_at(&Fake::new(), at(web(), Some(task.clone())), cx);
    until(cx, |cx| is_at(&shell, &web(), &task, cx));

    let now = cx.update(|_, cx| OpenAt::now(cx));
    assert_eq!((now.scope(), now.task()), (web(), Some(&task)));
    // What comes later does not take the person back.
    let other = key_in("web", 1);
    shell.update(cx, |shell, cx| shell.choose(other.clone(), cx));
    cx.update(|_, cx| Nook::of(cx).update(cx, |_, cx| cx.notify()));
    cx.run_until_parked();
    assert!(is_at(&shell, &web(), &other, cx));
}

#[gpui::test]
fn the_app_goes_on_at_what_needs_the_person_everywhere(cx: &mut TestAppContext) {
    let task = key(2);
    let (shell, _files, cx) = window_at(&Fake::new(), at(Scope::All, Some(task.clone())), cx);
    until(cx, |cx| is_at(&shell, &Scope::All, &task, cx));
}

#[gpui::test]
fn without_what_was_there_the_app_begins_as_always(cx: &mut TestAppContext) {
    let gone = Scope::Project("gone".parse().unwrap());
    let fake = Fake::new();
    fake.state().phase = TaskState::NeedsReview;
    let begins = {
        let (shell, _files, cx) = window(&fake, cx);
        shell.read_with(cx, |shell, _| {
            (shell.scope().clone(), shell.chosen().cloned())
        })
    };
    let from = at(gone, Some(key_in("gone", 3)));
    let (shell, _files, cx) = window_at(&fake, from, cx);
    let (scope, task) = begins;
    until(cx, |cx| is_at(&shell, &scope, task.as_ref().unwrap(), cx));
}

#[gpui::test]
fn the_window_comes_back_also_if_another_one_covers_it(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window(&Fake::new(), cx);
    let how = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        // As an update does, which is no part of the window.
        let now = cx.cx.update(OpenAt::now);
        (now.is_hidden, now.is_behind)
    };
    cx.simulate_visibility_change(WindowVisibility::Visible);
    assert_eq!(how(cx), (false, false));
    cx.deactivate_window();
    assert_eq!(how(cx), (false, true));
    // Another window covers it. Only one that `mac::hide` took away stays away.
    cx.simulate_visibility_change(WindowVisibility::Hidden);
    assert_eq!(how(cx), (false, true));
}
