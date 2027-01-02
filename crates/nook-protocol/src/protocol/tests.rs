use std::collections::BTreeSet;
use std::path::Path;

use nook_test_support::assert_golden;
use serde_json::{Value, json};

use super::Allowed;
use super::samples::features;
use super::{ErrorCode, PROTOCOL_VERSION, Request, Response, names_of_variants};
use crate::event::Event;

fn sample_requests() -> Vec<Request> {
    let features = features().into_iter();
    features.flat_map(|(_, samples)| samples.requests).collect()
}

fn sample_responses() -> Vec<Response> {
    let features = features().into_iter();
    features
        .flat_map(|(_, samples)| samples.responses)
        .collect()
}

/// Each field is on a line of its own, because Git could not merge two new fields in the same one.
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

/// Every event in the samples, as the database has it.
fn stored_events(value: &Value, events: &mut BTreeSet<String>) {
    match value {
        Value::Object(fields) => {
            if let (Some(kind), Some(data), true) = (
                fields.get("kind"),
                fields.get("data"),
                fields.contains_key("seq"),
            ) {
                events.insert(json!({ "kind": kind, "data": data }).to_string() + "\n");
            }
            fields
                .values()
                .for_each(|field| stored_events(field, events));
        }
        Value::Array(items) => items.iter().for_each(|item| stored_events(item, events)),
        _ => {}
    }
}

/// An update does not change the events of the tasks that are there. So a field that came later
/// needs a default, and a new name the one from before as an alias.
#[test]
fn the_events_of_every_release_can_be_read() {
    let releases = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/events");
    let own = releases.join(format!("{PROTOCOL_VERSION}.jsonl"));
    if !own.exists() {
        // Only a release raises the version, and its events stay as they are in the file.
        let mut events = BTreeSet::new();
        for response in sample_responses() {
            stored_events(&serde_json::to_value(response).unwrap(), &mut events);
        }
        assert_golden(&own, &events.into_iter().collect::<String>());
    }
    for file in std::fs::read_dir(releases).unwrap() {
        let file = file.unwrap().path();
        for event in std::fs::read_to_string(&file).unwrap().lines() {
            let read = serde_json::from_str::<Event>(event);
            assert!(read.is_ok(), "{}: {read:?}: {event}", file.display());
        }
    }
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

/// Protects `docs/security-model.md#an-answer-in-a-conversation`.
#[test]
fn only_a_person_types_in_a_conversation_or_answers_there() {
    let requests = sample_requests();
    let of_persons = requests
        .iter()
        .filter(|it| matches!(it.allowed(), Allowed::ToPersons { .. }));
    let names = of_persons.map(|it| serde_json::to_value(it).unwrap()["type"].take());
    let expected = [
        "answer_agent",
        "attach",
        "attach_lead",
        "break_off_agent",
        // Only one that begins a conversation.
        "run",
        "say_to_agent",
        // A lead could only start these, and not talk there.
        "start_conversation",
        "start_lead",
    ];
    let names: BTreeSet<_> = names.map(|it| it.as_str().unwrap().to_owned()).collect();
    assert_eq!(names, expected.map(str::to_owned).into());
}

/// Protects `docs/task-model.md#what-you-decide-is-about-the-run-that-you-saw`.
/// A new request about a task has to say for which run it was decided, or to be here.
#[test]
fn a_request_that_acts_on_a_task_can_name_the_run_that_was_seen() {
    let only_reads = [
        "count_operations",
        "draft_issue",
        "list_commits",
        "plan_fix",
        "plan_merge",
        "plan_pull_request",
        "read_text",
        "show_changes",
        "show_history",
        "show_task",
        "wait",
    ];
    // Of these, the person confirms a commit, or the note of a run.
    let confirmed = ["merge_pull_request", "open_issue", "open_pull_request"];
    // They show the conversation before the person does anything in it.
    let shows = ["attach", "follow_chat"];
    // They name the question, or the program of the agent, which is another one in the next run.
    let in_chat = ["answer_agent", "break_off_agent", "say_to_agent"];
    // No client but the command line asks for it, and that only of a closed task.
    let by_command = ["delete_logs"];
    let without: BTreeSet<&str> = [&only_reads[..], &confirmed, &shows, &in_chat, &by_command]
        .concat()
        .into_iter()
        .collect();

    let (mut about_tasks, mut with_run) = (BTreeSet::new(), BTreeSet::new());
    for request in sample_requests() {
        let mut json = serde_json::to_value(&request).unwrap();
        let name = json["type"].as_str().unwrap().to_owned();
        if json.get("task").is_none() {
            continue;
        }
        if !without.contains(&*name) && json.get("run").is_some() {
            json.as_object_mut().unwrap().remove("run");
            let read = serde_json::from_value::<Request>(json);
            assert!(read.is_ok(), "{name} needs no run: {read:?}");
            with_run.insert(name.clone());
        }
        about_tasks.insert(name);
    }
    about_tasks.retain(|name| !without.contains(&**name));
    assert_eq!(with_run, about_tasks);
}

/// Protects `docs/security-model.md#what-nook-protects`.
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
            Allowed::ToPersons { .. } => {}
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
        "list_projects",
        "find_project",
        "list_agents",
        "list_issues",
        "read_issue",
        "subscribe",
        "unsubscribe",
        "watch_usage",
        "watch_projects",
        "refresh_projects",
        "refresh_usage",
        "list_accounts",
        "hear_agent",
        "follow_chat",
    ];
    assert_eq!(for_agents, expected.map(str::to_owned).into());
    let named: BTreeSet<_> = with_yes.iter().map(|(name, _)| name.as_str()).collect();
    let expected = [
        "agree_to_issue",
        "close_pull_request",
        "decide_task",
        "drop_task",
        "hold_merge",
        "merge_pull_request",
    ];
    assert_eq!(named, expected.into(), "{with_yes:?}");
    let ways = with_yes.iter().filter(|(name, _)| name == "decide_task");
    assert!(ways.count() >= 2, "{with_yes:?}");
    for name in ["run", "retry_task", "add_project"] {
        assert!(for_leads.contains(name), "{name}: {for_leads:?}");
    }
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
    let fix = r#"{"type":"fix_task","project":"app","task":7,"faults":[],"prompt":"p"}"#;
    let fix = read(fix);
    assert!(matches!(fix, Request::FixTask { as_of: 0, .. }), "{fix:?}");
}
