use super::samples::features;
use super::{
    ErrorCode, PROTOCOL_VERSION, Reply, Request, Response, Session, SessionInput, parse_request,
};
use crate::service::engine::Engine;
use crate::service::peer::Peer;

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

fn handle(session: &mut Session, line: &str) -> Response {
    let reply = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(session.handle_line(&Engine::idle(), Peer::own(), line.as_bytes()));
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
fn that_the_projects_changed_is_heard_without_a_handshake_and_is_none() {
    let mut session = Session::new();

    let response = handle(&mut session, r#"{"type":"refresh_projects"}"#);

    assert_eq!(response, Response::RefreshRequested);
    assert_eq!(session, Session::AwaitingHello);
}

#[test]
fn the_settings_are_checked_also_for_a_client_of_another_version() {
    let mut session = Session::new();

    let response = handle(&mut session, r#"{"type":"check_settings"}"#);

    assert_eq!(response, Response::SettingsChecked { mistake: None });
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
