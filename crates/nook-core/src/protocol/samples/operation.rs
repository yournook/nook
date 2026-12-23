//! The examples of the messages of `operation`.

use serde_json::json;

use crate::operation::{Answer, Operation, Refusal};
use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};

pub(crate) fn all() -> Samples {
    let text = str::to_owned;
    let operations = [
        Operation::Command {
            command: text("git push"),
        },
        Operation::Edit {
            paths: vec![text("/w/a")],
        },
        Operation::Read { path: text("/w/a") },
        Operation::Web {
            target: text("https://example.com"),
        },
        Operation::Subagent {
            description: text("Look around"),
        },
        Operation::Skill {
            name: text("hello"),
        },
        Operation::Other {
            name: text("mcp__db__drop"),
            input: json!({ "id": 7 }),
        },
    ];
    let requests = operations.map(|operation| Request::AskOperation {
        secret: text("5ec7e7"),
        operation,
    });
    Samples {
        requests: requests.into(),
        responses: vec![
            Response::OperationAnswered(Answer::Allow),
            Response::OperationAnswered(Answer::Refuse(Refusal {
                reason: text("It leaves the machine."),
                instead: text("Commit it."),
            })),
        ],
        ..Samples::default()
    }
}
