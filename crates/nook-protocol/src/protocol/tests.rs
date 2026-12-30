use std::collections::BTreeSet;
use std::path::Path;

use nook_test_support::assert_golden;

use super::Allowed;
use super::samples::features;
use super::{ErrorCode, Request, Response, names_of_variants};
use crate::event::Event;
use crate::file_plan::What;

/// One of every request.
fn sample_requests() -> Vec<Request> {
    let features = features().into_iter();
    features.flat_map(|(_, samples)| samples.requests).collect()
}

/// One of every response, with every kind of event, every outcome of a cleaning, and
/// every error code.
fn sample_responses() -> Vec<Response> {
    let features = features().into_iter();
    features
        .flat_map(|(_, samples)| samples.responses)
        .collect()
}

/// The JSON of the `messages` with each field on a line of its own. On the wire, a message
/// is one line, but Git could not merge two new fields in the same one.
fn to_lines<T: serde::Serialize>(messages: &[T]) -> String {
    messages
        .iter()
        .map(|message| serde_json::to_string_pretty(message).unwrap() + "\n")
        .collect()
}

#[test]
fn the_wire_format_of_every_message_is_fixed() {
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/protocol");
    for (feature, samples) in features() {
        let requests = to_lines(&samples.requests);
        let inputs = to_lines(&samples.inputs);
        let responses = to_lines(&samples.responses);
        // An input can look like a request, so a file with some says what is what.
        let actual = if inputs.is_empty() {
            requests + &responses
        } else {
            format!(
                "# requests\n{requests}# input of an attached client\n{inputs}# responses\n{responses}"
            )
        };
        assert_golden(golden.join(format!("{feature}.jsonl")), &actual);
    }

    // A file that belongs to no feature is one whose samples nobody collects.
    let files: BTreeSet<String> = std::fs::read_dir(golden)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    let features = features().into_iter();
    let expected = features.map(|(feature, _)| format!("{feature}.jsonl"));
    assert_eq!(files, expected.collect());
}

#[test]
fn every_request_type_is_known() {
    let sampled: BTreeSet<String> = sample_requests()
        .iter()
        .map(|request| serde_json::to_value(request).unwrap()["type"].to_string())
        .collect();
    let known = Request::types().iter().map(|kind| format!("{kind:?}"));
    assert_eq!(sampled, known.collect());
}

/// Protects `docs/security-model.md#what-nook-protects`,
/// "An agent cannot decide about tasks by mistake."
#[test]
fn an_agent_may_read_and_say_what_it_does_and_nothing_else() {
    let (mut for_agents, mut for_leads) = (BTreeSet::new(), BTreeSet::new());
    let mut with_yes = BTreeSet::new();
    for request in sample_requests() {
        let json = serde_json::to_value(&request).unwrap();
        let name = json["type"].as_str().unwrap().to_owned();
        match request.allowed() {
            Allowed::ToAgents => drop(for_agents.insert(name)),
            Allowed::ToLeads => drop(for_leads.insert(name)),
            Allowed::WithYes(command) => drop(with_yes.insert((name, command))),
        }
    }

    let expected = [
        "hello",
        "ping",
        "show_changes",
        "wait",
        "list_tasks",
        "show_task",
        "read_text",
        "count_operations",
        "list_commits",
        "show_history",
        "show_project_history",
        "list_projects",
        "find_project",
        "list_agents",
        "list_issues",
        "read_issue",
        "subscribe",
        "watch_usage",
        "watch_projects",
        "refresh_projects",
        "refresh_usage",
        "list_accounts",
        "hear_agent",
    ];
    assert_eq!(for_agents, expected.map(str::to_owned).into());
    let named: BTreeSet<_> = with_yes.iter().map(|(name, _)| name.as_str()).collect();
    let expected = [
        "agree_to_issue",
        "close_pull_request",
        "decide_task",
        "drop_task",
        "merge_pull_request",
        "run_all",
    ];
    assert_eq!(named, expected.into(), "{with_yes:?}");
    // The others have only one way, which is the first or the second one.
    for (name, commands) in [("decide_task", 2), ("run_all", 1)] {
        let of_name: BTreeSet<_> = with_yes.iter().filter(|it| it.0 == name).collect();
        assert!(of_name.len() >= commands, "{name}: {with_yes:?}");
    }
    // Otherwise they only plan or add something.
    for name in ["run_all", "run", "attach", "add_project"] {
        assert!(for_leads.contains(name), "{name}: {for_leads:?}");
    }
}

/// A lead may give a file of tasks, but only the person can agree that tasks of it are dropped.
#[test]
fn a_file_needs_the_person_only_if_tasks_are_dropped() {
    let mut tried = 0;
    for mut request in sample_requests() {
        let Request::RunAll {
            file: Some(file), ..
        } = &request
        else {
            continue;
        };
        if !{ file.seen.iter().flatten() }.any(|step| step.what == What::Drop) {
            assert_eq!(request.allowed(), Allowed::ToLeads);
            continue;
        }
        assert!(matches!(request.allowed(), Allowed::WithYes(_)));
        // The same difference without them, which still changes something.
        let Request::RunAll {
            file: Some(file), ..
        } = &mut request
        else {
            unreachable!()
        };
        let steps = file.seen.as_mut().unwrap();
        steps.retain(|step| step.what != What::Drop);
        assert_ne!(steps.as_slice(), []);
        assert_eq!(request.allowed(), Allowed::ToLeads);
        tried += 1;
    }
    assert!(tried > 0);
}

#[test]
fn every_response_type_and_every_kind_of_event_has_a_sample() {
    let (mut types, mut kinds) = (BTreeSet::new(), BTreeSet::new());
    for response in sample_responses() {
        let json = serde_json::to_value(&response).unwrap();
        types.insert(json["type"].to_string());
        if let Response::Event(_) = response {
            kinds.insert(json["kind"].to_string());
        }
    }
    let named = |names: &[&str]| -> BTreeSet<String> {
        names.iter().map(|name| format!("{name:?}")).collect()
    };
    assert_eq!(types, named(names_of_variants::<Response>("type")));
    assert_eq!(kinds, named(names_of_variants::<Event>("kind")));
}

#[test]
fn only_a_newer_client_stops_a_daemon_with_no_active_task() {
    let mismatch = |client_protocol, active_tasks| {
        Response::error(
            ErrorCode::VersionMismatch {
                daemon_protocol: 2,
                client_protocol,
                active_tasks,
            },
            "versions differ",
        )
    };

    assert!(mismatch(3, 0).stops_the_daemon());
    assert!(!mismatch(3, 1).stops_the_daemon());
    assert!(!mismatch(1, 0).stops_the_daemon());
    let stopping = sample_responses()
        .into_iter()
        .filter(Response::stops_the_daemon)
        .count();
    assert_eq!(stopping, 1, "only the sample idle mismatch stops it");
}

#[test]
fn a_new_task_is_either_a_prompt_or_a_conversation() {
    let run = |work: &str| format!(r#"{{"type":"run","project":"app"{work}}}"#);
    for (work, refused) in [
        ("", Some("needs a `prompt` or a `conversation`")),
        (r#","prompt":"p","conversation":null"#, Some("not both")),
        (r#","prompt":"p""#, None),
        (r#","conversation":null"#, None),
        (r#","conversation":"p""#, None),
    ] {
        let read = serde_json::from_str::<Request>(&run(work));
        match refused {
            Some(why) => assert!(read.unwrap_err().to_string().contains(why), "{work}"),
            None => assert!(read.is_ok(), "{work}: {read:?}"),
        }
    }
}

#[test]
fn a_client_that_does_not_say_what_its_plan_of_a_fix_knew_is_understood() {
    let read = |line| serde_json::from_str::<Request>(line).unwrap();
    let plan = read(r#"{"type":"plan_fix","project":"app","task":7}"#);
    assert!(matches!(plan, Request::PlanFix { adds: 0, .. }), "{plan:?}");
    // Everything that no agent got is newer than that.
    let fix = r#"{"type":"fix_task","project":"app","task":7,"faults":[],"prompt":"p"}"#;
    let fix = read(fix);
    assert!(matches!(fix, Request::FixTask { as_of: 0, .. }), "{fix:?}");
}
