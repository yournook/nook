use nook_core::protocol::{LeadTask, PlanState};
use nook_core::task::{TaskId, TaskState};

use super::*;

fn drafted() -> LeadPlan {
    LeadPlan {
        conversation: 1,
        number: 2,
        project: "app".parse().unwrap(),
        label: "app".to_owned(),
        toml: "[[task]]\nprompt = \"a\"\n".to_owned(),
        state: PlanState::Open,
        command: "nook lead plan 2".to_owned(),
        limits: vec!["Add\nit: it reads less".to_owned()],
    }
}

fn added(state: TaskState) -> AddedTask {
    AddedTask {
        task: LeadTask {
            id: TaskId::new(24).unwrap(),
            project: "app".parse().unwrap(),
            label: "app".to_owned(),
            title: "Retry failed uploads".to_owned(),
            state,
        },
        reason: "waiting for\none of 1 slots".to_owned(),
    }
}

/// The answers to these `lines`, and what was asked for.
fn talk(lines: &[&str], answer: &Result<Done, String>) -> (Vec<Value>, Vec<Asked>) {
    let (mut output, mut asked) = (Vec::new(), Vec::new());
    let ask = |what| {
        asked.push(what);
        answer.clone()
    };
    serve(lines.join("\n").as_bytes(), &mut output, ask).unwrap();
    let output = String::from_utf8(output).unwrap();
    let answers = output.lines().map(|it| serde_json::from_str(it).unwrap());
    (answers.collect(), asked)
}

/// The answer to this one message, which asks for nothing.
fn says(message: &str) -> Value {
    let (answers, asked) = talk(&[message], &Err("no".to_owned()));
    assert_eq!(asked, [], "{message}");
    let [answer] = &answers[..] else {
        panic!("{message} has one answer: {answers:?}");
    };
    answer.clone()
}

fn calls(parameters: &Value) -> String {
    json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": parameters}).to_string()
}

#[test]
fn a_client_gets_the_version_that_it_asks_for_if_this_one_knows_it() {
    for (asked, given) in [
        (json!("2025-11-25"), "2025-11-25"),
        (json!("2025-06-18"), "2025-06-18"),
        (json!("2025-03-26"), "2025-11-25"),
        (json!("2024-11-05"), "2024-11-05"),
        (json!("2099-01-01"), "2025-11-25"),
        (json!(null), "2025-11-25"),
    ] {
        let parameters = json!({"protocolVersion": asked});
        let message = json!({"id": "a", "method": "initialize", "params": parameters});
        let expected = json!({
            "jsonrpc": "2.0",
            "id": "a",
            "result": {
                "protocolVersion": given,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "nook", "version": nook_core::VERSION},
            },
        });
        assert_eq!(says(&message.to_string()), expected);
    }
}

#[test]
fn there_are_two_tools_and_each_takes_only_what_it_names() {
    let answer = says(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#);
    let tools = answer["result"]["tools"].as_array().unwrap();
    let takes = |tool: &Value| {
        let schema = &tool["inputSchema"];
        assert_eq!(schema["additionalProperties"], json!(false));
        let properties = schema["properties"].as_object().unwrap();
        let names: Vec<_> = properties.keys().map(String::as_str).collect();
        json!([tool["name"], names, schema["required"]])
    };
    let expected = [
        json!([
            "add_task",
            ["project", "prompt", "title"],
            ["title", "prompt"]
        ]),
        json!(["draft_plan", ["plan", "project"], ["plan"]]),
    ];
    assert_eq!(tools.iter().map(takes).collect::<Vec<_>>(), expected);
}

#[test]
fn a_call_for_a_plan_drafts_it_and_the_agent_hears_that_nothing_is_made_yet() {
    let call = |arguments: Value| {
        calls(&json!({
            "name": "draft_plan",
            "arguments": arguments,
            "_meta": {"claudecode/toolUseId": "toolu_02"},
        }))
    };
    let good = call(json!({"project": "app", "plan": "[[task]]"}));
    let (answers, asked) = talk(&[&good], &Ok(Done::Plan(drafted())));
    let expected = AskedPlan {
        call: "toolu_02".to_owned(),
        project_name: Some("app".to_owned()),
        toml: "[[task]]".to_owned(),
    };
    assert_eq!(asked, [Asked::Plan(expected)]);
    let result = &answers[0]["result"];
    assert_eq!(result["isError"], json!(false));
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("The plan is drafted, as plan 2. No task of it is made yet."),
        "{text}"
    );
    assert!(text.contains("`nook lead plan 2`"), "{text}");
    assert_eq!(text.lines().last(), Some("Add it: it reads less"));

    for (arguments, why) in [
        (json!({"project": "app"}), "missing field `plan`"),
        (
            json!({"plan": "[[task]]", "title": "T"}),
            "unknown field `title`",
        ),
    ] {
        let answer = says(&call(arguments));
        assert_eq!(answer["result"]["isError"], json!(true));
        let text = answer["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("No plan was drafted: "), "{text}");
        assert!(text.contains(why), "{why}: {text}");
    }
}

#[test]
fn what_is_no_request_for_this_server_gets_the_error_of_json_rpc() {
    for (message, id, code) in [
        ("{", json!(null), -32700),
        ("[]", json!(null), -32600),
        ("3", json!(null), -32600),
        (r#"{"id":1}"#, json!(1), -32600),
        (r#"{"id":1,"method":2}"#, json!(1), -32600),
        (r#"{"id":1,"method":"prompts/list"}"#, json!(1), -32601),
        (
            r#"{"id":1,"method":"tools/call","params":{"name":"drop_task"}}"#,
            json!(1),
            -32602,
        ),
        (r#"{"id":1,"method":"tools/call"}"#, json!(1), -32602),
    ] {
        let answer = says(message);
        assert_eq!(answer["id"], id, "{message}");
        assert_eq!(answer["error"]["code"], code, "{message}");
    }
}

#[test]
fn a_notification_and_an_empty_line_get_no_answer_and_the_next_message_does() {
    let lines = [
        r#"{"method":"notifications/initialized"}"#,
        "",
        " \r",
        r#"{"method":"tools/call","params":{"name":"add_task","arguments":{"title":"a","prompt":"b"}}}"#,
        "{",
        r#"{"id":2,"method":"ping"}"#,
    ];
    let (answers, asked) = talk(&lines, &Ok(Done::Task(added(TaskState::Queued))));
    assert_eq!(asked, []);
    assert_eq!(answers.len(), 2, "{answers:?}");
    assert_eq!(answers[1], json!({"jsonrpc": "2.0", "id": 2, "result": {}}));
}

#[test]
fn a_call_asks_for_the_task_and_says_the_line_for_the_person() {
    let call = calls(&json!({
        "name": "add_task",
        "arguments": {"project": "app", "title": "T", "prompt": "P\nQ"},
        "_meta": {"claudecode/toolUseId": "toolu_01"},
    }));
    let queued = Ok(Done::Task(added(TaskState::Queued)));
    let (answers, asked) = talk(&[&call], &queued);
    let expected = AskedTask {
        call: "toolu_01".to_owned(),
        project_name: Some("app".to_owned()),
        title: "T".to_owned(),
        prompt: "P\nQ".to_owned(),
    };
    assert_eq!(asked, [Asked::Task(expected)]);
    let result = &answers[0]["result"];
    assert_eq!(result["isError"], json!(false));
    assert_eq!(result["content"][0]["type"], "text");
    let text = result["content"][0]["text"].as_str().unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert!(lines[0].starts_with("The task is made."), "{text}");
    assert_eq!(
        lines[1],
        "`+ task 24 for app · Retry failed uploads · queued`"
    );
    assert!(lines[2].starts_with("It is in the queue: "), "{text}");
    assert!(lines[2].ends_with("one of 1 slots"), "{text}");

    let mut running = added(TaskState::Running);
    let text = made(&running);
    assert!(text.ends_with(" · running`"), "{text}");
    running.task.title = "Fix `a` and ``b``".to_owned();
    let text = made(&running);
    let line = "\n```+ task 24 for app · Fix `a` and ``b`` · running```";
    assert!(text.ends_with(line), "{text}");
}

/// Without the ID of the agent, each call is one of its own.
#[test]
fn a_call_without_an_id_that_can_be_one_gets_a_new_one() {
    let with = |meta: Value| {
        let arguments = json!({"title": "T", "prompt": "P"});
        calls(&json!({"name": "add_task", "arguments": arguments, "_meta": meta}))
    };
    let none = with(json!(null));
    let bad = with(json!({"claudecode/toolUseId": "no ID"}));
    let (_, asked) = talk(&[&none, &none, &bad], &Err("no".to_owned()));
    let tasks: Vec<_> = { asked.iter() }
        .map(|it| match it {
            Asked::Task(task) => task,
            Asked::Plan(plan) => panic!("nobody asked for {plan:?}"),
        })
        .collect();
    let calls: Vec<_> = tasks.iter().map(|it| it.call.as_str()).collect();
    assert_eq!(calls.len(), 3);
    assert!(calls.iter().all(|it| is_id(it)), "{calls:?}");
    assert!(calls[0] != calls[1], "{calls:?}");
    assert_eq!(tasks[0].project_name, None);
}

#[test]
fn bad_arguments_and_a_refusal_are_told_to_the_agent_as_an_error_of_the_tool() {
    for (arguments, why) in [
        (json!({"title": "T"}), "missing field `prompt`"),
        (json!({"prompt": "P"}), "missing field `title`"),
        (json!({"title": 1, "prompt": "P"}), "expected a string"),
        (
            json!({"title": "T", "prompt": "P", "agent": "x"}),
            "unknown field `agent`",
        ),
        (json!(null), "No task was made: "),
    ] {
        let answer = says(&calls(&json!({"name": "add_task", "arguments": arguments})));
        assert_eq!(answer["result"]["isError"], json!(true));
        let text = answer["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("No task was made: "), "{text}");
        assert!(text.contains(why), "{why}: {text}");
    }
    let good = json!({"title": "T", "prompt": "P"});
    let call = calls(&json!({"name": "add_task", "arguments": good}));
    let (answers, _) = talk(&[&call], &Err("it is full".to_owned()));
    let expected = json!({"content": [{"type": "text", "text": "it is full"}], "isError": true});
    assert_eq!(answers[0]["result"], expected);
}

#[test]
fn only_a_lost_answer_is_asked_for_again_and_never_called_a_failure() {
    let made = || Sent::Done(Done::Task(added(TaskState::Queued)));
    let not_made = || Sent::NotDone(anyhow!("it is full"));
    let lost = || Sent::Lost(anyhow!("it broke"));
    let unknown = "Nobody knows whether the task was made: it broke.";
    let no_plan = "Nobody knows whether the plan was drafted: it broke.";
    for (tool, sent, expected) in [
        (Tool::Task, vec![made()], Ok(24)),
        (
            Tool::Task,
            vec![not_made()],
            Err("No task was made: it is full"),
        ),
        (Tool::Task, vec![lost(), made()], Ok(24)),
        (Tool::Task, vec![lost(), not_made()], Err(unknown)),
        (Tool::Task, vec![lost(), lost()], Err(unknown)),
        (Tool::Plan, vec![lost(), lost()], Err(no_plan)),
        (
            Tool::Plan,
            vec![not_made()],
            Err("No plan was drafted: it is full"),
        ),
    ] {
        let mut sent = sent.into_iter();
        let settled = settle(tool, || sent.next().expect("it is not sent so often"));
        assert_eq!(sent.count(), 0);
        match (settled, expected) {
            (Ok(Done::Task(added)), Ok(id)) => assert_eq!(added.task.id.get(), id),
            (Err(error), Err(start)) => assert!(error.starts_with(start), "{error}"),
            (settled, expected) => panic!("{settled:?} is not {expected:?}"),
        }
    }
}

#[test]
fn a_request_that_the_daemon_would_not_read_to_its_end_is_not_sent() {
    let task = |length: usize| {
        Asked::Task(AskedTask {
            call: "a".to_owned(),
            project_name: None,
            title: "T".to_owned(),
            prompt: "p".repeat(length),
        })
    };
    let plan = |length: usize| {
        Asked::Plan(AskedPlan {
            call: "a".to_owned(),
            project_name: None,
            toml: "p".repeat(length),
        })
    };
    let asks: [(&dyn Fn(usize) -> Asked, &str); 2] = [
        (&task, "the title and the prompt are too long"),
        (&plan, "the plan is too long"),
    ];
    for (asked, why) in asks {
        let around = serde_json::to_vec(&request("s".to_owned(), asked(0)).unwrap()).unwrap();
        // The end of the line is one more byte.
        let most = MAX_LINE_BYTES - around.len() - 1;
        assert!(request("s".to_owned(), asked(most)).is_ok());
        let error = request("s".to_owned(), asked(most + 1)).unwrap_err();
        assert_eq!(error.to_string(), why);
    }
}
