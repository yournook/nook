use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::rc::Rc;
use std::time::SystemTime;

use gpui::{TestAppContext, VisualTestContext};
use nook_app_link::{PrivateKey, RemoteComputer, pair};
use nook_app_model::nook_client::update::{Part, keep_answer};
use nook_app_model::nook_client::{Attempt as AtDaemon, attempt_over};
use nook_app_model::nook_protocol::lead::LeadOf;
use nook_app_model::nook_protocol::terminal::TerminalSize;
use nook_app_model::review::Attempt;
use tempfile::TempDir;

use super::*;
use crate::devices::{self, Devices};
use crate::fake::{Fake, key, until, window};
use crate::screens::new_version;
use crate::shell::Shell;

/// Longer than the pause after which somebody has finished what they did.
const AWHILE: Duration = Duration::from_secs(2);

const NEW: &str = "99.0.0";

/// It answers as the files beside it say, and writes down what it was asked. It waits no longer than
/// its test, whose directory goes with it, and no longer than the program of all tests.
const NOOK: &str = r#"#!/bin/sh
# The test can have ended, and its directory with it.
cd "$(dirname "$0")" || exit 1
echo "$*" >> asked
case "$1 $2" in
  "--version ") echo "nook 99.0.0" ;;
  "self update")
    while read -r step; do
      if [ "$step" = wait ]; then
        until [ -e goes-on ]; do
          { [ -e steps ] && kill -0 "$PPID"; } 2>/dev/null || exit 1
          sleep 0.01
        done
      else
        echo "$step"
      fi
    done < steps ;;
  "self can-open")
    if [ -e cannot-open ]; then echo "Error: a task is active" >&2; exit 1; fi ;;
esac
"#;

fn new() -> Version {
    NEW.parse().unwrap()
}

/// A `nook` and an app that are made up, in a directory.
pub(crate) struct Here {
    dir: TempDir,
    opened: Rc<RefCell<Vec<OpenAt>>>,
}

impl Here {
    pub(crate) fn start(cx: &mut VisualTestContext) -> Self {
        let here = Self {
            dir: tempfile::tempdir().unwrap(),
            opened: Rc::default(),
        };
        fs::create_dir(here.path(".nook")).unwrap();
        here.install("nook", NOOK);
        here.install_app(&Version::own());
        let opened = Rc::clone(&here.opened);
        let installed = Installed {
            nook: here.nook(),
            program: here.path("nook"),
            app: here.path("nook.app"),
            own: Program {
                path: here.path("app"),
                version: Version::own(),
                can_be_replaced: true,
            },
            opens: Box::new(move |at| {
                opened.borrow_mut().push(at.clone());
                Ok(())
            }),
        };
        cx.update(|_, cx| start_with(Some(installed), cx));
        here
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn nook(&self) -> NookDir {
        NookDir::new(self.path(".nook"))
    }

    /// Like an update, it puts another file in the place.
    fn install(&self, name: &str, script: &str) {
        let made = self.path("made");
        fs::write(&made, script).unwrap();
        fs::set_permissions(&made, fs::Permissions::from_mode(0o755)).unwrap();
        fs::rename(made, self.path(name)).unwrap();
    }

    fn install_app(&self, version: &Version) {
        self.install("app", &format!("#!/bin/sh\necho nook {version}\n"));
    }

    fn publish(&self, notes: Option<&str>) {
        keep_answer(&self.nook(), new(), notes).unwrap();
    }

    /// What the next update prints. At `wait` it waits for [`Here::go_on`].
    pub(crate) fn steps(&self, steps: &[&str]) {
        fs::write(self.path("steps"), steps.join("\n") + "\n").unwrap();
    }

    fn go_on(&self) {
        fs::write(self.path("goes-on"), "").unwrap();
    }

    pub(crate) fn count(&self, asked: &str) -> usize {
        let all = fs::read_to_string(self.path("asked")).unwrap_or_default();
        all.lines().filter(|it| it.starts_with(asked)).count()
    }

    fn has_opened(&self) -> usize {
        self.opened.borrow().len()
    }
}

pub(crate) const UPDATED: &str =
    r#"{"step":"updated","version":"99.0.0","active_tasks":0,"problem":null}"#;

fn line(cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|_, cx| Updates::of(cx).read(cx).line().map(Line::text))
}

pub(crate) fn stage(cx: &mut VisualTestContext) -> Stage {
    cx.update(|_, cx| Updates::of(cx).read(cx).stage().clone())
}

fn says(cx: &mut VisualTestContext) -> String {
    cx.update(|_, cx| Updates::of(cx).read(cx).sentences(cx).join(" "))
}

fn choices(cx: &mut VisualTestContext) -> Vec<Choice> {
    cx.update(|_, cx| Updates::of(cx).read(cx).choices(cx))
}

fn choose(choice: Choice, cx: &mut VisualTestContext) {
    cx.update(|_, cx| Updates::of(cx).update(cx, |it, cx| it.choose(choice, cx)));
}

/// Opens the dialog, and waits for the offer.
pub(crate) fn offered(here: &Here, cx: &mut VisualTestContext) {
    here.publish(Some("Faster."));
    cx.update(new_version::open);
    until(cx, |cx| matches!(stage(cx), Stage::Offer(_)));
}

fn write_about_a_task(text: &str, cx: &mut VisualTestContext) {
    let about = Attempt {
        run: 1,
        commit: None,
    };
    cx.update(|_, cx| {
        Nook::of(cx).update(cx, |nook, cx| nook.keep_draft(&key(1), &about, text, cx));
    });
}

#[gpui::test]
fn one_press_updates_and_the_app_starts_again_where_it_was(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let here = Here::start(cx);
    assert_eq!(line(cx), None);
    offered(&here, cx);
    until(cx, |cx| line(cx).as_deref() == Some("nook 99.0.0 is there"));
    here.steps(&[
        r#"{"step":"downloading","version":"99.0.0"}"#,
        r#"{"step":"checking"}"#,
        r#"{"step":"replacing"}"#,
        "wait",
        UPDATED,
    ]);
    choose(Choice::Update, cx);
    until(cx, |cx| stage(cx) == Stage::Updating(Part::Replace));
    cx.executor().advance_clock(AWHILE);
    assert_eq!(here.has_opened(), 0);

    here.go_on();
    until(cx, |_| here.has_opened() > 0);

    let at = here.opened.borrow()[0].clone();
    shell.read_with(cx, |shell, _| {
        assert_eq!(at.scope(), *shell.scope());
        assert!(at.task().is_some() && at.task() == shell.chosen());
    });
    assert!(!at.is_hidden);
    let app = here.path("nook.app");
    let both = format!("self update --steps --app {}", app.display());
    assert_eq!((here.count("self update"), here.count(&both)), (1, 1));

    // It ends once, also if the end takes some looks.
    let asked = here.count("self can-open");
    here.install_app(&new());
    until(cx, |cx| {
        line(cx).as_deref() == Some("nook 99.0.0 is installed")
    });
    assert_eq!((here.has_opened(), here.count("self can-open")), (1, asked));
}

#[gpui::test]
fn what_is_not_sent_is_named_and_holds_the_app(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window(&Fake::new(), cx);
    let here = Here::start(cx);
    offered(&here, cx);
    write_about_a_task("Use tabs", cx);
    here.steps(&[UPDATED]);
    choose(Choice::Update, cx);

    let about = "nook 99.0.0 is installed. What you wrote about task 1 of App is not sent.";
    until(cx, |cx| says(cx).starts_with(about));

    assert_eq!(choices(cx), [Choice::Close]);
    cx.executor().advance_clock(AWHILE);
    let asked = here.count("self can-open");
    // Some looks later.
    here.install_app(&new());
    until(cx, |cx| {
        line(cx).as_deref() == Some("nook 99.0.0 is installed")
    });
    assert_eq!(here.has_opened(), 0);
    assert_eq!(
        here.count("self can-open"),
        asked,
        "it is not asked in vain"
    );

    write_about_a_task("", cx);
    until(cx, |_| here.has_opened() > 0);
}

#[gpui::test]
fn nobody_who_does_something_loses_their_screen(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let here = Here::start(cx);
    offered(&here, cx);
    here.steps(&[UPDATED]);
    fs::write(here.path("cannot-open"), "").unwrap();
    choose(Choice::Update, cx);
    until(cx, |cx| matches!(stage(cx), Stage::Waiting(..)));
    assert!(says(cx).ends_with("The new version says: a task is active"));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.executor().advance_clock(AWHILE);
    let is_at_rest = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|_, cx| Shell::is_at_rest(cx))
    };
    assert!(is_at_rest(cx));
    for (begins, ends) in [
        // A task is open, and then another dialog over the one about the update.
        ("enter", "escape"),
        ("cmd-n", "escape"),
        ("ctrl-f x", "escape escape"),
        ("g", "escape"),
    ] {
        cx.simulate_keystrokes(begins);
        cx.run_until_parked();
        cx.executor().advance_clock(AWHILE);
        if begins != "g" {
            assert!(!is_at_rest(cx), "{begins}");
        }
        cx.simulate_keystrokes(ends);
        assert!(!is_at_rest(cx), "right after {ends}");
        cx.executor().advance_clock(AWHILE);
        assert!(is_at_rest(cx), "{begins} {ends}");
    }
    cx.simulate_click(
        gpui::point(gpui::px(2.), gpui::px(2.)),
        gpui::Modifiers::none(),
    );
    assert!(!is_at_rest(cx), "right after a click");
    cx.executor().advance_clock(AWHILE);
    assert!(is_at_rest(cx));
    cx.update(new_version::open);
    cx.run_until_parked();
    assert!(is_at_rest(cx));
    cx.simulate_keystrokes("cmd-n");
    cx.run_until_parked();
    cx.executor().advance_clock(AWHILE);
    assert!(!is_at_rest(cx));
    assert_eq!(here.has_opened(), 0);

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    fs::remove_file(here.path("cannot-open")).unwrap();
    cx.executor().advance_clock(AWHILE);
    until(cx, |_| here.has_opened() > 0);
    assert!(shell.read_with(cx, |shell, _| !shell.is_board_in_front()));
}

#[gpui::test]
fn an_answer_that_is_on_its_way_is_waited_for(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (shell, _files, cx) = window(&fake, cx);
    Here::start(cx);
    assert!(cx.update(|_, cx| Shell::is_at_rest(cx)));
    fake.state().holds = Some("decide");
    cx.update(|window, cx| {
        shell.update(cx, |_, cx| {
            let key = key(1);
            crate::nook::order(
                move |machine| machine.approve(&key, 2, ""),
                |_, _, _, _| {},
                window,
                cx,
            );
        });
    });
    until(cx, |_| fake.count("decide 1") > 0);
    assert!(!cx.update(|_, cx| Shell::is_at_rest(cx)));
    fake.state().holds = None;
    until(cx, |cx| cx.update(|_, cx| Shell::is_at_rest(cx)));
}

#[gpui::test]
fn an_app_that_was_replaced_by_another_program_starts_again_after_a_press(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window(&Fake::new(), cx);
    let here = Here::start(cx);
    here.publish(None);
    until(cx, |cx| line(cx).is_some());
    here.install_app(&new());
    until(cx, |cx| {
        line(cx).as_deref() == Some("nook 99.0.0 is installed")
    });
    cx.update(new_version::open);
    cx.run_until_parked();
    cx.executor().advance_clock(AWHILE);
    assert_eq!(choices(cx), [Choice::StartAgain, Choice::Close]);
    // Nobody has asked for it yet.
    assert_eq!(here.count("self can-open"), 0);

    choose(Choice::StartAgain, cx);
    until(cx, |_| here.has_opened() > 0);
    assert_eq!(here.count("self update"), 0);
}

#[gpui::test]
fn a_button_that_says_that_it_updates_needs_no_second_press(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window(&Fake::new(), cx);
    let here = Here::start(cx);
    // Because it is due.
    until(cx, |_| here.count("self ask") == 1);
    // For an app that is older than the daemon.
    here.steps(&["wait", UPDATED]);
    cx.update(new_version::update);
    until(cx, |cx| matches!(stage(cx), Stage::Updating(_)));
    cx.update(new_version::update);
    here.go_on();
    cx.executor().advance_clock(AWHILE);
    until(cx, |_| here.has_opened() > 0);
    assert_eq!(here.count("self update"), 1);
    assert_eq!(here.count("self ask"), 1, "not for the update");

    // And for one that is newer, which has nothing to start again for.
    let here = Here::start(cx);
    let own = Version::own();
    let only_nook = r#"{"step":"updated","version":"OWN","active_tasks":0,"problem":"Stop it"}"#;
    here.steps(&[&only_nook.replace("OWN", &own.to_string())]);
    cx.update(new_version::update);
    until(cx, |cx| stage(cx) == Stage::Newest);
    assert_eq!(
        says(cx),
        format!("nook {own} is the newest version. Stop it")
    );
    cx.executor().advance_clock(AWHILE);
    cx.run_until_parked();
    assert_eq!(here.has_opened(), 0);
}

#[gpui::test]
fn an_update_that_failed_says_why_and_changes_nothing(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window(&Fake::new(), cx);
    let here = Here::start(cx);
    offered(&here, cx);
    here.steps(&[r#"{"step":"failed","why":"the checksum is wrong"}"#]);
    choose(Choice::Update, cx);
    until(cx, |cx| matches!(stage(cx), Stage::CouldNotUpdate(_)));
    assert!(says(cx).ends_with("the checksum is wrong"));
    assert_eq!(choices(cx), [Choice::TryAgain, Choice::Close]);

    here.steps(&[UPDATED]);
    choose(Choice::TryAgain, cx);
    until(cx, |cx| {
        cx.executor().advance_clock(AWHILE);
        here.has_opened() > 0
    });
}

#[gpui::test]
fn a_build_for_developers_looks_for_nothing_and_says_so_if_somebody_asks(cx: &mut TestAppContext) {
    let (shell, _files, cx) = window(&Fake::new(), cx);
    let here = Here::start(cx);
    here.publish(None);
    cx.update(|_, cx| start_with(None, cx));
    cx.update(new_version::open);
    cx.run_until_parked();
    assert!(!shell.read_with(cx, |shell, _| shell.is_board_in_front()));
    assert!(says(cx).starts_with("This is a build for developers"));
    assert_eq!(choices(cx), [Choice::Close]);
    assert_eq!(line(cx), None);
}

#[gpui::test]
fn nook_asks_for_a_new_version_when_that_is_due(cx: &mut TestAppContext) {
    let (_shell, _files, cx) = window(&Fake::new(), cx);
    let here = Here::start(cx);
    until(cx, |_| here.count("self ask") == 1);
    let known = nook_app_model::nook_client::update::look(&here.nook(), SystemTime::now());
    assert!(!known.unwrap().is_due);
}

#[gpui::test]
fn after_an_update_a_lost_daemon_is_looked_for_at_once(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (_shell, _files, cx) = window(&fake, cx);
    let here = Here::start(cx);
    offered(&here, cx);
    let is_online =
        |cx: &mut VisualTestContext| cx.update(|_, cx| Nook::read(cx).snapshot().link.is_online());
    fake.leave();
    until(cx, |cx| !is_online(cx));
    assert_eq!(fake.state().starts, 0);

    here.steps(&[UPDATED]);
    choose(Choice::Update, cx);

    until(cx, |cx| is_online(cx));
    assert_eq!(fake.state().starts, 1);
}

/// A phone that talks to the lead of a project.
fn phone(fake: &Fake, here: &Here, cx: &mut VisualTestContext) -> impl Sized + use<> {
    fake.listen(&here.nook().socket());
    let files = here.path(".nook/devices");
    fs::create_dir(&files).unwrap();
    // The system chooses a port, so that tests do not take those of each other.
    let kept = r#"{"is_on":false,"port":0,"devices":[]}"#;
    fs::write(files.join("devices.json"), kept).unwrap();
    let code = cx.update(|_, cx| {
        devices::start(here.dir.path(), cx);
        let devices = Devices::of(cx).read(cx);
        let host = devices.host().unwrap();
        host.start().unwrap();
        host.make_code().unwrap()
    });
    let key = PrivateKey::generate().unwrap();
    let computer = pair(&code.link().parse().unwrap(), &key, "My phone").unwrap();
    let stream = RemoteComputer::new(key, computer, |_| {})
        .connect()
        .unwrap();
    let Ok(AtDaemon::Ready(connection)) = attempt_over(stream, AWHILE) else {
        panic!("the fake has the same version");
    };
    let app = LeadOf::Project("app".parse().unwrap());
    connection.attach_lead(app, TerminalSize::DEFAULT).unwrap()
}

#[gpui::test]
fn a_conversation_on_a_paired_device_is_not_cut(cx: &mut TestAppContext) {
    let fake = Fake::new();
    let (_shell, _files, cx) = window(&fake, cx);
    let here = Here::start(cx);
    let session = phone(&fake, &here, cx);
    until(cx, |cx| cx.update(|_, cx| Devices::is_in_conversation(cx)));
    offered(&here, cx);
    here.steps(&[UPDATED]);
    choose(Choice::Update, cx);
    until(cx, |cx| {
        says(cx).contains("conversation with an agent on a paired device")
    });
    cx.executor().advance_clock(AWHILE);
    assert_eq!(here.has_opened(), 0);

    drop(session);
    until(cx, |_| here.has_opened() > 0);
}
