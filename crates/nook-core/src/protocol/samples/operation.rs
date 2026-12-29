//! The examples of the messages of `operation`.

use serde_json::json;

use crate::operation::{Answer, Message, Operation, OperationEnd, Refusal, Said, event};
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
    let asks = operations.map(|operation| Said::Asks {
        call: Some(text("toolu_1")),
        operation,
    });
    let ends = [
        (OperationEnd::Succeeded, false),
        (OperationEnd::Succeeded, true),
        (OperationEnd::Failed, false),
    ];
    let ends = ends.map(|(end, leaves_running)| Said::Ended {
        call: text("toolu_1"),
        end,
        leaves_running,
    });
    let said = [Said::Started, Said::Interrupted]
        .into_iter()
        .chain(asks)
        .chain(ends);
    let last_message = Some(text("Done."));
    let said = said.chain([Said::Ends { last_message }]);
    let requests = said.map(|said| Request::HearAgent {
        secret: text("5ec7e7"),
        message: Message {
            session: Some(text("caca5620")),
            transcript: Some("/u/caca5620.jsonl".into()),
            text: None,
            said,
        },
    });
    let mut responses = vec![
        Response::OperationAnswered(Answer::Allow),
        Response::OperationAnswered(Answer::Refuse(Refusal {
            reason: text("It leaves the machine."),
            instead: text("Commit it."),
        })),
    ];
    responses.extend(event::samples::all());
    Samples {
        requests: requests.collect(),
        responses,
        ..Samples::default()
    }
}
