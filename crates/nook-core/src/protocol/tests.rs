use std::collections::BTreeSet;
use std::path::Path;

use nook_test_support::assert_golden;

use super::samples::features;
use super::{
    ErrorCode, PROTOCOL_VERSION, Reply, Request, Response, Session, SessionInput, VERSION,
    names_of_variants, parse_request,
};
use crate::engine::Engine;
use crate::event::Event;
use crate::peer::Peer;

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
fn every_sample_survives_a_round_trip() {
    for request in sample_requests() {
        let line = serde_json::to_vec(&request).unwrap();
        assert_eq!(parse_request(&line), Ok(request));
    }
    for input in features()
        .into_iter()
        .flat_map(|(_, samples)| samples.inputs)
    {
        let line = serde_json::to_vec(&input).unwrap();
        assert_eq!(
            serde_json::from_slice::<SessionInput>(&line).unwrap(),
            input
        );
    }
    for response in sample_responses() {
        let line = serde_json::to_vec(&response).unwrap();
        assert_eq!(serde_json::from_slice::<Response>(&line).unwrap(), response);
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

/// Protects `docs/security-model.md#what-nook-protects`,
/// "An agent cannot decide about tasks by mistake."
#[test]
fn an_agent_may_read_and_say_what_it_does_and_nothing_else() {
    let mut for_agents = BTreeSet::new();
    let mut for_people = BTreeSet::new();
    for request in sample_requests() {
        let json = serde_json::to_value(&request).unwrap();
        let types = if request.is_for_agents() {
            &mut for_agents
        } else {
            &mut for_people
        };
        types.insert(json["type"].as_str().unwrap().to_owned());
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
        // Only with the secret of a lead, which decides about them.
        "add_lead_task",
        "draft_lead_plan",
        "read_lead_issues",
        "suggest_lead_tasks",
        "read_stopped_tasks",
        "take_small_step",
    ];
    assert_eq!(for_agents, expected.map(str::to_owned).into());
    for name in [
        "run",
        "decide_task",
        "plan_behind",
        "update_task",
        "merge_pull_request",
        "attach",
        "plan_issues",
        "plan_agreement",
        "agree_to_issue",
        "find_repositories",
        "propose_project",
        "add_project",
        "rename_project",
        "arrange_project",
        "add_group",
        "rename_group",
        "remove_group",
        "restart_daemon",
        "add_account",
        "use_account",
        "rename_account",
        "remove_account",
        "start_lead",
        "show_lead",
        "attach_lead",
        "list_leads",
        "clear_lead",
        "read_lead_log",
        "show_lead_plan",
        "add_lead_plan",
        "turn_down_lead_plan",
        "let_lead",
    ] {
        assert!(for_people.contains(name), "{name}: {for_people:?}");
    }
}

/// Protects `docs/lead.md#small-things`. A lead that asks the daemon directly has no word for these.
#[test]
fn a_lead_has_no_way_to_ask_for_what_only_a_person_does() {
    let line = |step: &str| {
        let line = serde_json::json!({
            "type": "take_small_step", "secret": "5ec7e7", "call": "toolu_01", "task": 1,
            "step": step, "reason": "a log says so",
        });
        line.to_string()
    };
    assert!(parse_request(line("retry").as_bytes()).is_ok());
    for step in [
        "approve", "reject", "merge", "drop", "stop", "answer", "allow", "recheck", "resume",
    ] {
        let refused = handle(&mut Session::Ready, &line(step));
        assert_eq!(error_code(&refused), &ErrorCode::InvalidRequest, "{step}");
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

fn handle(session: &mut Session, line: &str) -> Response {
    handle_bytes(session, line.as_bytes())
}

fn handle_bytes(session: &mut Session, line: &[u8]) -> Response {
    let reply = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(session.handle_line(&Engine::idle(), Peer::own(), line));
    match reply {
        Reply::One(response) => response,
        other => panic!("expected a response, got {other:?}"),
    }
}

fn error_code(response: &Response) -> &ErrorCode {
    match response {
        Response::Error { code, .. } => code,
        other => panic!("expected an error, got {other:?}"),
    }
}

fn hello_line(protocol: u32) -> String {
    format!(r#"{{"type":"hello","protocol":{protocol}}}"#)
}

#[test]
fn a_handshake_with_the_right_version_makes_the_session_ready() {
    let mut session = Session::new();

    let response = handle(&mut session, &hello_line(PROTOCOL_VERSION));

    assert_eq!(
        response,
        Response::Welcome {
            protocol: PROTOCOL_VERSION,
            version: VERSION.to_owned(),
        }
    );
    assert_eq!(session, Session::Ready);
    assert_eq!(handle(&mut session, r#"{"type":"ping"}"#), Response::Pong);
}

#[test]
fn a_command_before_the_handshake_is_refused_and_the_session_keeps_waiting() {
    let mut session = Session::new();

    let response = handle(&mut session, r#"{"type":"ping"}"#);

    assert_eq!(error_code(&response), &ErrorCode::HandshakeRequired);
    assert_eq!(session, Session::AwaitingHello);
}

#[test]
fn that_the_projects_changed_is_heard_without_a_handshake_and_is_none() {
    let mut session = Session::new();

    let response = handle(&mut session, r#"{"type":"refresh_projects"}"#);

    assert_eq!(response, Response::RefreshRequested);
    assert_eq!(session, Session::AwaitingHello);
}

#[test]
fn a_handshake_with_another_version_reports_both_versions() {
    let mut session = Session::new();
    let client = PROTOCOL_VERSION + 1;

    let response = handle(&mut session, &hello_line(client));

    assert_eq!(
        error_code(&response),
        &ErrorCode::VersionMismatch {
            daemon_protocol: PROTOCOL_VERSION,
            client_protocol: client,
            active_tasks: 0,
        }
    );
    let Response::Error { message, .. } = response else {
        unreachable!()
    };
    assert!(message.contains(&PROTOCOL_VERSION.to_string()), "{message}");
    assert!(message.contains(&client.to_string()), "{message}");
    assert_eq!(session, Session::AwaitingHello);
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
fn a_bad_line_gets_its_error_code_and_the_session_stays_usable() {
    let cases: [(&str, ErrorCode); 10] = [
        ("not json", ErrorCode::InvalidJson),
        ("", ErrorCode::InvalidJson),
        (r#"{"type":"nope"}"#, ErrorCode::UnknownCommand),
        ("[1, 2]", ErrorCode::InvalidRequest),
        (r#"{"protocol":1}"#, ErrorCode::InvalidRequest),
        (r#"{"type":7}"#, ErrorCode::InvalidRequest),
        (r#"{"type":"hello"}"#, ErrorCode::InvalidRequest),
        (
            r#"{"type":"hello","protocol":"one"}"#,
            ErrorCode::InvalidRequest,
        ),
        (
            r#"{"type":"run","project":"../x","prompt":"p"}"#,
            ErrorCode::InvalidRequest,
        ),
        (
            r#"{"type":"wait","project":"app","task":0}"#,
            ErrorCode::InvalidRequest,
        ),
    ];
    let mut session = Session::new();
    for (line, code) in cases {
        let response = handle(&mut session, line);
        assert_eq!(error_code(&response), &code, "line {line:?}");
    }

    let response = handle(&mut session, &hello_line(PROTOCOL_VERSION));

    assert!(matches!(response, Response::Welcome { .. }));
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

#[test]
fn a_line_that_is_not_utf8_is_invalid_json() {
    let response = handle_bytes(&mut Session::new(), &[b'{', 0xff, 0xfe]);

    assert_eq!(error_code(&response), &ErrorCode::InvalidJson);
}

#[test]
fn a_failed_handshake_after_a_good_one_keeps_the_session_ready() {
    let mut session = Session::new();
    handle(&mut session, &hello_line(PROTOCOL_VERSION));

    let response = handle(&mut session, &hello_line(PROTOCOL_VERSION + 1));

    assert!(matches!(
        error_code(&response),
        ErrorCode::VersionMismatch { .. }
    ));
    assert_eq!(session, Session::Ready);
}

#[test]
fn unknown_fields_are_ignored() {
    assert_eq!(
        parse_request(br#"{"type":"ping","extra":[1]}"#),
        Ok(Request::Ping)
    );
}
