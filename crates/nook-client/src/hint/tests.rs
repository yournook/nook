use nook_core::config::IS_PERSONAL;
use nook_core::event::NOTHING_CHECKED;
use nook_core::paths::NookDir;
use nook_core::protocol::Response;
use serde_json::{Deserializer, Value};

use crate::ssh::Host;

/// One of every answer of the daemon, as the tests of the protocol have them.
const ANSWERS: [&str; 10] = [
    include_str!("../../../nook-core/tests/golden/protocol/behind.jsonl"),
    include_str!("../../../nook-core/tests/golden/protocol/file_plan.jsonl"),
    include_str!("../../../nook-core/tests/golden/protocol/issue.jsonl"),
    include_str!("../../../nook-core/tests/golden/protocol/projects.jsonl"),
    include_str!("../../../nook-core/tests/golden/protocol/pull_request.jsonl"),
    include_str!("../../../nook-core/tests/golden/protocol/run_all.jsonl"),
    include_str!("../../../nook-core/tests/golden/protocol/shared.jsonl"),
    include_str!("../../../nook-core/tests/golden/protocol/status.jsonl"),
    include_str!("../../../nook-core/tests/golden/protocol/subscription.jsonl"),
    include_str!("../../../nook-core/tests/golden/protocol/task.jsonl"),
];

/// Where Nook names commands in an answer, and in how many of [`ANSWERS`].
const SAID: [(&str, usize); 13] = [
    ("/message", 8),
    ("/mistakes/0/message", 2),
    ("/data/detail", 2),
    ("/issues/problem", 3),
    ("/issues/no_tasks", 3),
    ("/issues/left_out/0/reason", 3),
    ("/hints/0", 1),
    ("/kind_hints/0", 5),
    ("/cannot_resume", 1),
    ("/push_failed/detail", 1),
    ("/pull_request_unreachable/detail", 1),
    ("/tasks/0/push_failed/detail", 1),
    ("/tasks/0/pull_request_unreachable/detail", 1),
];

#[test]
fn what_the_daemon_says_names_the_commands_for_the_other_machine() {
    const HERE: &str = "`nook task drop 9`";
    const THERE: &str = "`nook --host build task drop 9`";
    let build = Host::new("build", &NookDir::new("/home/me/.nook")).unwrap();
    let read = |value: &Value| serde_json::from_value::<Response>(value.clone()).ok();
    let mut counts = SAID.map(|(path, _)| (path, 0));
    for sample in ANSWERS
        .iter()
        .flat_map(|samples| Deserializer::from_str(samples).into_iter::<Value>())
    {
        let mut here = sample.unwrap();
        if read(&here).is_none() {
            continue; // It is a request.
        }
        // What a person wrote, and what goes back to the daemon, stay.
        for path in ["/tasks/0/prompt", "/issues/left_out/0/title", "/title"] {
            if let Some(text) = here.pointer_mut(path) {
                *text = HERE.into();
            }
        }
        if here["type"] == "pull_request_plan" {
            here["target"]["early"] = HERE.into();
        }
        let mut there = here.clone();
        for (path, count) in &mut counts {
            if let Some(text) = here.pointer_mut(path) {
                *text = HERE.into();
                *there.pointer_mut(path).unwrap() = THERE.into();
                *count += 1;
            }
        }
        let named = build.commands_of(read(&here).unwrap());
        assert_eq!(named, read(&there).unwrap());
    }
    assert_eq!(counts, SAID);
}

/// Every sample of an answer after `edit`, which says whether it is about this one.
fn answers(edit: impl Fn(&mut Value) -> bool) -> Vec<Response> {
    let samples = ANSWERS.into_iter();
    let values = samples.flat_map(|it| Deserializer::from_str(it).into_iter::<Value>());
    values
        .filter_map(|value| {
            let mut value = value.unwrap();
            serde_json::from_value::<Response>(value.clone()).ok()?;
            edit(&mut value).then(|| serde_json::from_value(value).unwrap())
        })
        .collect()
}

#[test]
fn the_reason_of_a_task_is_for_the_other_machine_only_if_it_is_an_error_of_nook() {
    const HERE: &str = "it is missing in ~/.nook/nook.toml";
    const THERE: &str = "it is missing in ~/.nook/nook.toml on build";
    let build = Host::new("build", &NookDir::new("/home/me/.nook")).unwrap();
    let with = |state: &str, reason: &str| {
        answers(|value| {
            let places = [
                ("/state", "/reason"),
                ("/tasks/0/state", "/tasks/0/reason"),
                ("/created/0/state", "/created/0/reason"),
                ("/changed/0/state", "/changed/0/reason"),
                ("/data/to", "/data/reason"),
            ];
            let mut found = false;
            for (of_state, of_reason) in places {
                if value.pointer(of_state).is_some() && value.pointer(of_reason).is_some() {
                    *value.pointer_mut(of_state).unwrap() = state.into();
                    *value.pointer_mut(of_reason).unwrap() = reason.into();
                    found = true;
                }
            }
            found
        })
    };
    let named = |responses: Vec<Response>| {
        let responses = responses.into_iter();
        responses
            .map(|it| build.commands_of(it))
            .collect::<Vec<_>>()
    };
    assert_eq!(named(with("error", HERE)), with("error", THERE));
    assert_eq!(named(with("failed", HERE)), with("failed", HERE));
    let no_gate = |after: &str| {
        let said = NOTHING_CHECKED.replace("nook.toml has", &format!("nook.toml{after} has"));
        with("needs_review", &format!("{said}, and a note: {HERE}"))
    };
    assert_eq!(named(no_gate("")), no_gate(" on build"));
    let all = with("error", HERE);
    let kinds = |is_kind: fn(&Response) -> bool| all.iter().any(is_kind);
    assert!(kinds(|it| matches!(it, Response::Task(_))));
    assert!(kinds(|it| matches!(it, Response::Tasks { .. })));
    assert!(kinds(|it| matches!(it, Response::BehindChanged { .. })));
    assert!(kinds(|it| matches!(it, Response::FileApplied { .. })));
    assert!(kinds(|it| matches!(it, Response::TaskDetails(_))));
    assert!(kinds(|it| matches!(it, Response::Snapshot(_))));
    assert!(kinds(|it| matches!(it, Response::Event(_))));
}

#[test]
fn only_the_signal_that_no_gate_ran_names_the_settings_of_the_other_machine() {
    const HERE: &str = "no gate in ~/.nook/nook.toml";
    let build = Host::new("build", &NookDir::new("/home/me/.nook")).unwrap();
    let with = |no_gate: &str| {
        answers(|value| {
            let Some(signals) = value.get_mut("signals") else {
                return false;
            };
            signals[0]["kind"] = "no_gate".into();
            signals[0]["detail"] = no_gate.into();
            signals[1]["detail"] = HERE.into();
            true
        })
    };
    let details = with(HERE);
    assert_eq!(details.len(), 1);
    let named: Vec<_> = { details.into_iter() }
        .map(|it| build.commands_of(it))
        .collect();
    assert_eq!(named, with("no gate in ~/.nook/nook.toml on build"));
}

#[test]
fn a_setting_that_belongs_to_each_person_stays_one_of_this_machine() {
    let build = Host::new("build", &NookDir::new("/home/me/.nook")).unwrap();
    let text = format!("nook.toml is not valid:\nnotify.sound: {IS_PERSONAL}\n~/.nook/nook.toml");
    assert_eq!(build.commands_in(&text), format!("{text} on build"));
}

#[test]
fn each_command_in_a_text_is_for_the_other_machine() {
    let build = Host::new("build", &NookDir::new("/home/me/.nook")).unwrap();
    for (text, expected) in [
        ("no command, `git push`", "no command, `git push`"),
        (
            "run `nook task change 9 --not-after 1`, or `nook task drop 9`",
            "run `nook --host build task change 9 --not-after 1`, or \
             `nook --host build task drop 9`",
        ),
        (
            "`nook project start` starts it again",
            "`nook --host build project start` starts it again",
        ),
        (
            "run `nook init` in it, or `nook project relocate <project>` if it was moved",
            "run `nook init` on build in it, or `nook project relocate <project>` on build \
             if it was moved",
        ),
        (
            "run `nook daemon stop`, then `nook self update`",
            "run `nook daemon stop` on build, then `nook self update` on build",
        ),
        (
            "run `gh auth login`, or `gh auth status` shows the login",
            "run `gh auth login` on build, or `gh auth status` on build shows the login",
        ),
        ("this was cut: `gh auth", "this was cut: `gh auth"),
        (
            "add an [[agent]] to ~/.nook/nook.toml or to nook.toml",
            "add an [[agent]] to ~/.nook/nook.toml on build or to nook.toml",
        ),
    ] {
        assert_eq!(build.commands_in(text), expected);
    }
}
