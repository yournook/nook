use nook_agent::Said;
use serde_json::json;

use crate::operation::{Answer, Answered, Message, Operation, OperationEnd, Refusal, event};
use crate::protocol::samples::Samples;
use crate::protocol::{Request, Response};

pub fn all() -> Samples {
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
    let ends = [OperationEnd::Succeeded, OperationEnd::Failed];
    let ends = ends.map(|end| Said::Ended {
        call: text("toolu_1"),
        end,
    });
    let said = [Said::Started].into_iter().chain(asks).chain(ends);
    let requests = said.map(|said| Request::HearAgent {
        secret: text("5ec7e7"),
        message: Message {
            session: Some(text("caca5620")),
            transcript: Some("/u/caca5620.jsonl".into()),
            can_be_told: matches!(said, Said::Ended { .. }),
            said,
        },
    });
    let refusal = Refusal {
        reason: text("It leaves the machine."),
        instead: text("Commit it."),
    };
    let answered = |answer, news| Response::OperationAnswered(Answered { answer, news });
    let mut responses = vec![
        answered(Answer::Allow, None),
        answered(Answer::Allow, Some(text("It is late."))),
        answered(Answer::Refuse(refusal), None),
    ];
    responses.extend(event::samples::all());
    Samples {
        requests: requests.collect(),
        responses,
        ..Samples::default()
    }
}
