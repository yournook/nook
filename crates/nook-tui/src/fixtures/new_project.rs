//! A project that is added without a `nook.toml`.

use std::path::Path;
use std::time::Duration;

use nook_core::event::{LeftProcess, OtherTask, WaitsFor};
use nook_core::init::{Draft, NookToml, Preset};
use nook_core::protocol::{EndedStep, StepFailure, TrialProgress, TrialStep};
use nook_core::task::TaskId;

use super::*;
use crate::app::App;
use crate::asker::Offer;
use crate::project_form::{Added, Change, Changed, How};
use crate::theme::Scheme;

/// The file for the first of [`repositories`] if it is of the kinds `names`. Of `none`, it
/// has no gate, and of `javascript`, it copies `.env`.
pub(crate) fn offer(names: &[&str]) -> Offer {
    let folder = Path::new(HOME).join("shop/api");
    let gates = names.iter().filter(|name| **name != "none").map(|name| {
        format!(
            "\n[[gate]]\nname = \"{name}-test\"\ncommand = \"scripts/test-{name}.sh --all\"\n\
             timeout = \"10m\"\n"
        )
    });
    let gates = gates.collect::<Vec<_>>().concat();
    let text = format!(
        "# How nook works on this project. It reads the file from the default branch, so commit \
         it.\n\n[[agent]]\nname = \"main\"\nkind = \"claude-code\"\nmodel = \"opus\"\n\
         {gates}\n# [worktree]\n# setup = \"npm ci\"\n# copy = [\".env\"]\n\n\
         # [[protect]]\n# paths = [\"docs/spec/**\"]\n# reason = \"Specs are approved by humans\"\n"
    );
    let copied = names.contains(&"javascript").then(|| ".env".to_owned());
    Offer {
        path: folder.join("nook.toml"),
        folder,
        presets: { names.iter() }
            .map(|name| Preset::named(name).unwrap())
            .collect(),
        draft: Draft {
            has_gate: !gates.is_empty(),
            text,
            copied: copied.into_iter().collect(),
        },
    }
}

/// The user adds the first of [`repositories`], and sees its file for the kinds `found`.
pub(crate) fn choosing(scheme: Scheme, found: &[&str]) -> App {
    let mut app = managing(scheme);
    press_keys(&mut app, "\u{10}n");
    app.event(Event::Key(KeyCode::Enter.into()));
    let (form, _) = answers::asked(app.asks.pop().unwrap());
    app.answered(answers::offered(form, offer(found)));
    app
}

/// That the project was added as `shop`, and what became of its file.
pub(crate) fn was_added(app: &App, form: u64, nook_toml: NookToml) -> crate::asker::Answer {
    let spaces = app.spaces.iter();
    let mut projects: Vec<_> = spaces
        .map(|space| (project(space.project.as_str()), space.label.clone()))
        .collect();
    projects.push((project("shop"), "shop".to_owned()));
    let added = Added {
        project: "shop".parse().unwrap(),
        how: How::New,
        nook_toml: Ok(nook_toml),
        kind_hints: Vec::new(),
    };
    let changed = Changed {
        projects,
        added: Some(added),
        ..Changed::default()
    };
    answers::project_changed(form, Change::Add, Ok(changed))
}

/// The same after the user took the file and it was written.
pub(crate) fn created(scheme: Scheme, found: &[&str]) -> App {
    let mut app = choosing(scheme, found);
    app.event(Event::Key(KeyCode::Enter.into()));
    let (form, _) = answers::asked(app.asks.pop().unwrap());
    let path = offer(found).path;
    let answer = was_added(&app, form, NookToml::Created(path));
    app.answered(answer);
    app
}

/// The same after the user has agreed to the trial.
pub(crate) fn trying(scheme: Scheme) -> App {
    let mut app = created(scheme, &["rust"]);
    press_keys(&mut app, "y");
    app.to_trial.clear();
    app
}

/// Something new about the trial that is open.
pub(crate) fn tells(app: &mut App, progress: TrialProgress) {
    let number = app.new_project.as_ref().unwrap().number;
    app.trial(number, Ok(progress));
}

pub(crate) fn gate(name: &str) -> TrialStep {
    TrialStep::Gate(name.to_owned())
}

/// How a step ended, with the output if it did not pass.
pub(crate) fn ended(step: TrialStep, failed: Option<&str>) -> TrialProgress {
    TrialProgress::Ended(EndedStep {
        step,
        duration: Duration::from_millis(2300),
        failure: failed.map(|output| StepFailure {
            reason: "exited with code 101".to_owned(),
            output: output.to_owned(),
        }),
    })
}

pub(crate) fn over(is_stopped: bool) -> TrialProgress {
    let left = Vec::new();
    TrialProgress::Over { is_stopped, left }
}

/// Every step of the dialog, by the name of the picture.
pub(crate) fn new_project_screens(scheme: Scheme, _: (u16, u16)) -> Vec<(&'static str, App)> {
    let output = "running 12 tests\ntest export::quotes_a_comma ... FAILED\n\n\
                  test result: FAILED. 11 passed; 1 failed\n";
    let after = |told: Vec<TrialProgress>| {
        let mut app = trying(scheme);
        for progress in told {
            tells(&mut app, progress);
        }
        app
    };
    let waits = TrialProgress::Waiting {
        step: gate("coverage"),
        waits_for: WaitsFor::Task(OtherTask {
            project: Some("web".parse().unwrap()),
            task: TaskId::new(19),
        }),
    };
    let runs = TrialProgress::Started { step: gate("test") };
    let left = LeftProcess {
        pid: 4242,
        command: "/usr/bin/java org.gradle.launcher.Daemon".to_owned(),
        started: None,
    };
    let failed = TrialProgress::Over {
        is_stopped: false,
        left: vec![left],
    };
    let setup = || ended(TrialStep::Setup, None);
    vec![
        ("new-project-file", choosing(scheme, &["rust"])),
        ("new-project-no-gate", choosing(scheme, &["none"])),
        (
            "new-project-copies",
            choosing(scheme, &["go", "javascript"]),
        ),
        ("new-project-offer", created(scheme, &["rust"])),
        ("new-project-runs", after(vec![setup(), runs, waits])),
        (
            "new-project-failed",
            after(vec![setup(), ended(gate("test"), Some(output)), failed]),
        ),
        (
            "new-project-passed",
            after(vec![setup(), ended(gate("test"), None), over(false)]),
        ),
        ("new-project-written", {
            let mut app = created(scheme, &["rust"]);
            press_keys(&mut app, "n");
            app
        }),
    ]
}

#[test]
fn the_dialog_about_a_new_project_shows_its_file_and_then_the_trial_of_its_gates() {
    crate::golden::golden_screens(&crate::golden::ALL, new_project_screens);
}
