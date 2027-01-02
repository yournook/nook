use nook_core::service::protocol::{MAX_LINE_BYTES, Request};
use nook_protocol::chat::Question;
use serde_json::json;

use super::{Kind, Said, of_one_line};

#[test]
fn a_question_that_is_too_long_is_told_without_what_it_says() {
    let claude: Kind = "claude-code".parse().unwrap();
    let read = claude.hook().unwrap().read;
    for (len, is_told) in [(1000, true), (MAX_LINE_BYTES, false)] {
        let input = json!({
            "hook_event_name": "PermissionRequest", "session_id": "s", "cwd": "/w",
            "tool_name": "Write", "permission_suggestions": [],
            "tool_input": { "file_path": "/w/a", "content": "x".repeat(len) },
        });
        let message = read(input.to_string().as_bytes()).unwrap();
        let request = of_one_line("secret".to_owned(), message).unwrap();
        assert!(serde_json::to_vec(&request).unwrap().len() < MAX_LINE_BYTES);
        let Request::HearAgent { message, .. } = request else {
            panic!("another request");
        };
        let Said::AsksPerson(asking) = message.said else {
            panic!("it asks nothing");
        };
        let text = String::new();
        let is_empty = asking.question == Question::Unclear { text };
        assert_eq!(is_empty, !is_told, "{len}");
    }
}
