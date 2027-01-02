use std::collections::BTreeMap;
use std::path::Path;
use std::time::SystemTime;

use jiff::Timestamp;
use serde_json::{Value, json};

use super::super::hook::HOOK;
use super::CHAT;
use crate::chat::{
    CallEnd, CallKey, Called, Choice, Covered, Detail, Item, Look, Noted, Picked, Question, Reply,
    Shown,
};
use crate::{Operation, Said};

/// As Claude Code 2.1.358 sends it.
fn request(tool: &str, input: &Value, suggestions: &Value) -> Vec<u8> {
    let request = json!({
        "session_id": "s", "transcript_path": "/t/s.jsonl", "cwd": "/w", "prompt_id": "p",
        "permission_mode": "default", "effort": { "level": "medium" },
        "hook_event_name": "PermissionRequest", "tool_name": tool, "tool_input": input,
        "permission_suggestions": suggestions,
    });
    request.to_string().into_bytes()
}

fn asked(request: &[u8]) -> (Question, CallKey) {
    match (HOOK.read)(request).unwrap().said {
        Said::AsksPerson(asking) => (asking.question, asking.key),
        said => panic!("it asks no person: {said:?}"),
    }
}

fn decision(request: &[u8], reply: &Reply) -> Value {
    let told = (CHAT.answer)(request, reply).unwrap();
    assert_eq!((told.code, told.stderr.as_str()), (0, ""));
    let mut output: Value = serde_json::from_str(&told.stdout).unwrap();
    let output = output["hookSpecificOutput"].take();
    assert_eq!(output["hookEventName"], "PermissionRequest");
    output["decision"].clone()
}

fn questions() -> Value {
    json!({ "questions": [
        { "question": "Where should the count be kept?", "header": "Count", "multiSelect": false,
          "options": [{ "label": "Database", "description": "Survives a restart" },
                      { "label": "Memory", "description": "Gone after a restart" }] },
        { "question": "Which checks?", "header": "Checks", "multiSelect": true,
          "options": [{ "label": "Unit", "description": "Fast" },
                      { "label": "Lint", "description": "Faster" },
                      { "label": "End to end", "description": "Slow" }] },
    ] })
}

const YES: Reply = Reply::Yes {
    for_conversation: false,
};
const ALWAYS: Reply = Reply::Yes {
    for_conversation: true,
};

fn no(why: &str) -> Reply {
    Reply::No {
        why: why.to_owned(),
    }
}

#[test]
fn a_question_with_options_gets_the_labels_that_were_picked() {
    let request = request("AskUserQuestion", &questions(), &json!([]));
    let choice = |label: &str, about: &str| Choice {
        label: label.to_owned(),
        about: about.to_owned(),
    };
    let (question, _) = asked(&request);
    let Question::Choose { items } = question else {
        panic!("{question:?}");
    };
    let first = Item {
        header: "Count".to_owned(),
        text: "Where should the count be kept?".to_owned(),
        options: vec![
            choice("Database", "Survives a restart"),
            choice("Memory", "Gone after a restart"),
        ],
        several: false,
    };
    assert_eq!((&items[0], items[1].several), (&first, true));

    let picked = |options: &[usize], own: Option<&str>| Picked {
        options: options.to_vec(),
        own: own.map(str::to_owned),
    };
    let reply = Reply::Choose {
        items: vec![picked(&[], Some(" On paper \n")), picked(&[0, 2], None)],
    };
    let mut input = questions();
    input["answers"] = json!({
        "Where should the count be kept?": "On paper", "Which checks?": "Unit, End to end",
    });
    let allowed = json!({ "behavior": "allow", "updatedInput": input });
    assert_eq!(decision(&request, &reply), allowed);
    let denied = json!({ "behavior": "deny", "message": "Ask me later." });
    assert_eq!(decision(&request, &no(" Ask me later.\n")), denied);
}

#[test]
fn a_question_with_a_part_that_nook_does_not_know_is_only_for_the_terminal() {
    let mut asks = questions();
    asks["questions"][1]["options"][0]["preview"] = "a picture".into();
    // The agent gets the answers by the texts and the labels.
    let mut same_text = questions();
    same_text["questions"][1]["question"] = "Where should the count be kept?".into();
    let mut same_label = questions();
    same_label["questions"][1]["options"][2]["label"] = "Unit".into();
    let plan = json!({ "plan": "1. Count", "allowedPrompts": [{ "tool": "Bash" }] });
    for (tool, input, text) in [
        (
            "AskUserQuestion",
            asks,
            "Where should the count be kept?\nWhich checks?",
        ),
        (
            "AskUserQuestion",
            same_text,
            "Where should the count be kept?\nWhere should the count be kept?",
        ),
        (
            "AskUserQuestion",
            same_label,
            "Where should the count be kept?\nWhich checks?",
        ),
        ("ExitPlanMode", plan, "1. Count"),
        ("ExitPlanMode", json!({}), ""),
    ] {
        let request = request(tool, &input, &json!([]));
        let unclear = Question::Unclear {
            text: text.to_owned(),
        };
        assert_eq!(asked(&request).0, unclear);
        for reply in [YES, no("Later."), Reply::Choose { items: Vec::new() }] {
            (CHAT.answer)(&request, &reply).unwrap_err();
        }
    }
}

/// The terminal shows its dialog also if nook cannot read what it asks.
#[test]
fn a_request_that_nook_cannot_read_still_asks() {
    let whole = || -> Value {
        let request = request("Bash", &json!({ "command": "ls" }), &json!([]));
        serde_json::from_slice(&request).unwrap()
    };
    let mut blocked = whole();
    blocked["blocked_path"] = "/etc".into();
    let (mut no_path, mut no_tool) = (whole(), whole());
    no_path["tool_name"] = "Glob".into();
    no_path["tool_input"] = json!({ "pattern": "*", "path": null });
    no_tool["tool_name"] = Value::Null;
    for (request, text) in [(blocked, "ls"), (no_path, ""), (no_tool, "")] {
        let request = request.to_string().into_bytes();
        let unclear = Question::Unclear {
            text: text.to_owned(),
        };
        assert_eq!(asked(&request).0, unclear);
        for reply in [YES, no("Later.")] {
            (CHAT.answer)(&request, &reply).unwrap_err();
        }
    }
}

#[test]
fn a_person_sees_every_part_of_what_they_allow() {
    let detail = |name: &str, text: &str| Detail {
        name: name.to_owned(),
        text: text.to_owned(),
    };
    let edit =
        json!({ "file_path": "/w/a", "old_string": "a", "new_string": "b", "replace_all": true });
    let bash = json!({ "command": "ls", "dangerouslyDisableSandbox": true });
    for (tool, input, operation, details) in [
        (
            "Bash",
            bash,
            json!({ "kind": "command", "command": "ls" }),
            vec![detail("dangerouslyDisableSandbox", "true")],
        ),
        (
            "Edit",
            edit,
            json!({ "kind": "edit", "paths": ["/w/a"] }),
            vec![
                detail("old_string", "a"),
                detail("new_string", "b"),
                detail("replace_all", "true"),
            ],
        ),
        (
            "mcp__db__drop",
            json!({ "id": [7] }),
            json!({ "kind": "other", "name": "mcp__db__drop" }),
            vec![detail("id", "[7]")],
        ),
    ] {
        let Question::Permit {
            operation: asked,
            details: mut seen,
            for_conversation,
        } = asked(&request(tool, &input, &json!([]))).0
        else {
            panic!("{tool} asks for no permission");
        };
        assert_eq!(serde_json::to_value(asked).unwrap(), operation);
        // The order of the fields is not a part of it.
        let place = |it: &Detail| details.iter().position(|other| other == it);
        seen.sort_by_key(place);
        assert_eq!(seen, details);
        assert_eq!(for_conversation, []);
    }
}

/// docs/security-model.md#an-answer-in-a-conversation
#[test]
fn a_yes_allows_this_request_and_only_on_request_what_was_shown_for_the_conversation() {
    let input = json!({ "command": "npm run lint" });
    let mode = json!({ "type": "setMode", "mode": "acceptEdits", "destination": "session" });
    let folder =
        json!({ "type": "addDirectories", "directories": ["/"], "destination": "session" });
    let adds = |rules: Value, destination: &str| {
        json!({
            "type": "addRules", "rules": rules, "behavior": "allow", "destination": destination,
        })
    };
    let npm = json!([{ "toolName": "Bash", "ruleContent": "npm run *" }]);
    let web =
        json!([{ "toolName": "WebFetch", "ruleContent": "domain:a.b" }, { "toolName": "Skill" }]);
    let odd = json!([{ "toolName": "Bash", "ruleContent": 7 }]);
    let lasting = json!([{ "toolName": "Bash", "ruleContent": "ls", "expires": "never" }]);
    let mut wider = adds(npm.clone(), "session");
    wider["alsoFor"] = json!(["Edit"]);
    let all = json!([{ "toolName": "Bash" }, { "toolName": "Bash", "ruleContent": "*" }]);
    let commands = |rule: Option<&str>| Covered::Commands {
        rule: rule.map(str::to_owned),
    };
    let tool = |name: &str, rule: Option<&str>| Covered::Tool {
        name: name.to_owned(),
        rule: rule.map(str::to_owned),
    };
    let mut denies = adds(npm.clone(), "session");
    denies["behavior"] = "deny".into();
    for (suggestions, covers) in [
        (json!([mode, folder]), vec![]),
        (json!([denies]), vec![]),
        (json!([adds(odd, "session")]), vec![]),
        (json!([adds(lasting, "session")]), vec![]),
        // The known one says less than all of it.
        (json!([adds(npm.clone(), "session"), wider]), vec![]),
        (
            json!([adds(all, "session")]),
            vec![commands(None), commands(None)],
        ),
        (
            json!([mode, adds(npm.clone(), "localSettings")]),
            vec![commands(Some("npm run *"))],
        ),
        (
            json!([adds(web, "session")]),
            vec![tool("WebFetch", Some("domain:a.b")), tool("Skill", None)],
        ),
    ] {
        let request = request("Bash", &input, &suggestions);
        let Question::Permit {
            for_conversation, ..
        } = asked(&request).0
        else {
            panic!("it asks for no permission");
        };
        assert_eq!(for_conversation, covers);
        let once = json!({ "behavior": "allow", "updatedInput": input });
        assert_eq!(decision(&request, &YES), once);
        if covers.is_empty() {
            (CHAT.answer)(&request, &ALWAYS).unwrap_err();
        }
    }
    let suggestions = json!([mode, folder, adds(npm.clone(), "localSettings")]);
    let for_all = decision(&request("Bash", &input, &suggestions), &ALWAYS);
    // Not in the settings of the person, and without another mode or folder.
    assert_eq!(for_all["updatedPermissions"], json!([adds(npm, "session")]));
    let refusal = decision(&request("Bash", &input, &suggestions), &no(" "));
    assert_eq!(refusal["behavior"], "deny");
    assert_ne!(refusal["message"].as_str().unwrap().trim(), "");
}

#[test]
fn a_plan_is_approved_as_it_was_shown() {
    let input = json!({ "plan": "1. Count", "planFilePath": "/p/a.md" });
    let request = request("ExitPlanMode", &input, &json!([]));
    let plan = Question::Plan {
        text: "1. Count".to_owned(),
    };
    assert_eq!(asked(&request).0, plan);
    let allowed = json!({ "behavior": "allow", "updatedInput": input });
    assert_eq!(decision(&request, &YES), allowed);
}

const AT: &str = "2027-01-02T09:17:22.576Z";

fn at() -> SystemTime {
    AT.parse::<Timestamp>().unwrap().into()
}

fn read(mut line: Value) -> Vec<Noted> {
    line["timestamp"] = AT.into();
    (CHAT.read)(line.to_string().as_bytes())
}

fn prompt(content: &Value) -> Value {
    json!({
        "type": "user", "isSidechain": false, "message": { "role": "user", "content": content },
        "origin": { "kind": "human" }, "promptSource": "typed",
    })
}

fn reply(blocks: &Value) -> Value {
    json!({ "type": "assistant", "message": { "role": "assistant", "content": blocks } })
}

fn person(text: &str) -> Noted {
    Noted::Person {
        at: Some(at()),
        text: text.to_owned(),
    }
}

#[test]
fn a_record_says_what_the_person_and_the_agent_said() {
    let agent = |text: &str| Noted::Agent {
        at: Some(at()),
        text: text.to_owned(),
    };
    let unknown = Noted::Unknown { at: Some(at()) };
    let text = |text: &str| json!({ "type": "text", "text": text });
    for (line, noted) in [
        (prompt(&json!("Go on.")), vec![person("Go on.")]),
        (
            prompt(&json!([text("See this."), { "type": "image", "source": {} }])),
            vec![person("See this."), unknown.clone()],
        ),
        (
            reply(&json!([{ "type": "thinking", "thinking": "Hm." }, text("Done."), text(" ")])),
            vec![agent("Done.")],
        ),
        (
            reply(&json!([{ "type": "a_new_block" }])),
            vec![unknown.clone()],
        ),
        (json!({ "type": "user" }), vec![Noted::Unknown { at: None }]),
        (json!({ "type": "api-request", "params": {} }), vec![]),
    ] {
        assert_eq!(read(line.clone()), noted, "{line}");
    }
    assert_eq!((CHAT.read)(b" "), []);
    assert_eq!((CHAT.read)(b"{"), [Noted::Unknown { at: None }]);
}

#[test]
fn what_claude_code_wrote_for_the_model_is_not_from_the_person() {
    for (field, value) in [
        ("isMeta", json!(true)),
        ("isSidechain", json!(true)),
        ("isCompactSummary", json!(true)),
        ("origin", json!({ "kind": "task-notification" })),
    ] {
        let mut line = prompt(&json!("Go on."));
        line[field] = value;
        assert!(read(line).is_empty(), "{field}");
    }
    for (text, is_from_person) in [
        ("Go on.", true),
        ("<command-name>/clear</command-name>", false),
        ("[Request interrupted by user]", false),
    ] {
        let mut line = prompt(&json!(text));
        line.as_object_mut().unwrap().remove("origin");
        assert_eq!(!read(line).is_empty(), is_from_person, "{text}");
    }
}

#[test]
fn a_pasted_text_has_no_marks() {
    let pasted = "<pasted_content id=\"9a\">\nrow 1\nrow 2\n</pasted_content id=\"9a\">\n";
    for (text, plain) in [
        (format!("\n\n{pasted}"), "row 1\nrow 2"),
        (
            format!("See:\n\n{pasted}and that"),
            "See:\nrow 1\nrow 2\nand that",
        ),
        (
            format!("\n\n{pasted}\n\n{pasted}"),
            "row 1\nrow 2\nrow 1\nrow 2",
        ),
        (
            "<pasted_content id=\"9a\">\nno end".to_owned(),
            "<pasted_content id=\"9a\">\nno end",
        ),
    ] {
        assert_eq!(read(prompt(&json!(text))), [person(plain)], "{text}");
    }
}

fn calls(name: &str, input: &Value) -> (CallKey, Called) {
    let block = json!([{ "type": "tool_use", "id": "t1", "name": name, "input": input }]);
    match read(reply(&block)).pop() {
        Some(Noted::Calls { id, call, .. }) => {
            assert_eq!(id, "t1");
            (call.key, call.what)
        }
        noted => panic!("it is no call: {noted:?}"),
    }
}

/// The record writes the fields in another order than the hook, see section 1.14 of
/// docs/agent-behavior.md.
#[test]
fn the_record_proves_what_became_of_the_question_that_was_asked() {
    let other_order = json!({ "questions": [
        { "multiSelect": false, "header": "Count", "question": "Where?",
          "options": [{ "description": "Lasts", "label": "Database" }] } ] });
    let asks = json!({ "questions": [
        { "question": "Where?", "header": "Count",
          "options": [{ "label": "Database", "description": "Lasts" }], "multiSelect": false } ] });
    let (_, key) = asked(&request("AskUserQuestion", &asks, &json!([])));
    let question = Called::Question {
        texts: vec!["Where?".to_owned()],
    };
    assert_eq!(
        calls("AskUserQuestion", &other_order),
        (key.clone(), question)
    );
    assert_ne!(calls("AskUserQuestion", &questions()).0, key);
    assert_ne!(calls("Bash", &asks).0, key);

    let bash = json!({ "command": "ls", "description": "List" });
    let (_, key) = asked(&request("Bash", &bash, &json!([])));
    let command = Operation::Command {
        command: "ls".to_owned(),
    };
    assert_eq!(
        calls("Bash", &bash),
        (key.clone(), Called::Operation(command))
    );
    let begins = json!({
        "type": "call-started", "toolUseId": "t1", "name": "Bash", "input": bash,
    });
    let id = "t1".to_owned();
    assert_eq!(read(begins), [Noted::Begins { id, key }]);
}

/// The record has the command of the model, and the question has the one that runs.
#[test]
fn a_call_that_a_hook_of_the_person_changed_is_still_the_same() {
    let bash = |command: &str, purpose: &str| json!({ "command": command, "description": purpose });
    let changed = bash("rtk read a.txt", "Show a");
    let (_, key) = asked(&request("Bash", &changed, &json!([])));
    let is_same = |tool: &str, input: &Value| calls(tool, input).0.is_same_call(&key);
    assert!(is_same("Bash", &bash("cat a.txt", "Show a")));
    assert!(is_same("Bash", &changed));
    assert!(!is_same("Bash", &bash("cat a.txt", "Show b")));
    assert!(!is_same("Agent", &bash("cat a.txt", "Show a")));
    let silent = |command: &str| calls("Bash", &json!({ "command": command })).0;
    assert!(!silent("ls").is_same_call(&silent("pwd")));
}

/// Claude Code names the record of the conversation, and the call is only in that of the subagent.
#[test]
fn what_a_subagent_asks_is_proved_by_its_own_record() {
    let input = json!({ "command": "make", "description": "Build" });
    let of_agent = request("Bash", &input, &json!([]));
    let message = (HOOK.read)(&of_agent).unwrap();
    assert_eq!(message.transcript.unwrap(), Path::new("/t/s.jsonl"));
    let mut of_subagent: Value = serde_json::from_slice(&of_agent).unwrap();
    of_subagent["agent_id"] = "a1b2".into();
    of_subagent["agent_type"] = "general-purpose".into();
    let message = (HOOK.read)(of_subagent.to_string().as_bytes()).unwrap();
    let record = Path::new("/t/s/subagents/agent-a1b2.jsonl");
    assert_eq!(message.transcript.unwrap(), record);
    let Said::AsksPerson(asking) = message.said else {
        panic!("it asks no person: {:?}", message.said);
    };
    assert_eq!(asking.subagent.unwrap(), "general-purpose");

    let call = json!({ "type": "tool_use", "id": "t1", "name": "Bash", "input": input });
    let mut calls = reply(&json!([{ "type": "text", "text": "I build it." }, call]));
    calls["isSidechain"] = true.into();
    let noted = read(calls);
    assert!(
        matches!(&noted[..], [Noted::Calls { call, .. }] if call.key == asking.key),
        "{noted:?}"
    );
    let result = json!([{ "type": "tool_result", "tool_use_id": "t1", "content": "" }]);
    let mut ends = prompt(&result);
    ends["isSidechain"] = true.into();
    assert!(matches!(&read(ends)[..], [Noted::Ends { id, .. }] if id == "t1"));
}

#[test]
fn a_record_says_how_a_call_ended() {
    let plan = Called::Plan {
        text: "1. Count".to_owned(),
    };
    assert_eq!(
        calls("ExitPlanMode", &json!({ "plan": "1. Count" })).1,
        plan
    );
    let odd = Called::Operation(Operation::Other {
        name: "Bash".to_owned(),
        input: Value::Null,
    });
    assert_eq!(calls("Bash", &json!({ "cmd": "ls" })).1, odd);

    let answers = json!({ "answers": { "Where?": "Database" } });
    let reject = json!({ "decision": "reject", "source": "hook" });
    let accept = json!({ "decision": "accept", "source": "user_temporary" });
    let (failed, refused) = (json!("Error: 1"), json!("Error: no"));
    for (is_error, decision, result, end, allowed, answered) in [
        (
            false,
            &accept,
            &answers,
            CallEnd::Succeeded,
            Some(true),
            vec![("Where?".to_owned(), "Database".to_owned())],
        ),
        (
            false,
            &Value::Null,
            &Value::Null,
            CallEnd::Succeeded,
            Some(true),
            vec![],
        ),
        (true, &accept, &failed, CallEnd::Failed, Some(true), vec![]),
        // Somebody pressed Esc in the dialog, or the command failed.
        (
            true,
            &Value::Null,
            &Value::Null,
            CallEnd::Failed,
            None,
            vec![],
        ),
        (
            true,
            &reject,
            &refused,
            CallEnd::Refused,
            Some(false),
            vec![],
        ),
    ] {
        let block = json!([{ "type": "tool_result", "tool_use_id": "t1", "content": "", "is_error": is_error }]);
        let mut line = prompt(&block);
        line.as_object_mut().unwrap().remove("origin");
        line["permissionDecision"] = decision.clone();
        line["toolUseResult"] = result.clone();
        let ends = Noted::Ends {
            id: "t1".to_owned(),
            end,
            allowed,
            answers: answered,
        };
        assert_eq!(read(line), [ends]);
    }
}

#[test]
fn the_records_are_in_the_home_of_the_account() {
    let of = |variables: &[(&str, &str)]| {
        let variables = variables.iter().map(|&(name, it)| (name.into(), it.into()));
        (CHAT.records)(&variables.collect::<BTreeMap<_, _>>())
    };
    let own = [("HOME", "/h"), ("CLAUDE_CONFIG_DIR", "/a")];
    assert_eq!(of(&own).as_deref(), Some(Path::new("/a/projects")));
    assert_eq!(
        of(&own[..1]).as_deref(),
        Some(Path::new("/h/.claude/projects"))
    );
    assert_eq!(of(&[]), None);
}

/// See section 1.14 of docs/agent-behavior.md.
#[test]
fn a_long_text_is_typed_in_short_pieces() {
    let pasted = |piece: &str| format!("\x1b[200~{piece}\x1b[201~");
    let keys = |text: &str| String::from_utf8((CHAT.keys)(text)).unwrap();
    assert_eq!(keys("Go on.\nNow."), pasted("Go on.\nNow."));
    let rows = [pasted("1\n2\n"), pasted("3\n4")].concat();
    assert_eq!(keys("1\n2\n3\n4"), rows);
    let long = [pasted(&"長".repeat(400)), pasted("い")].concat();
    assert_eq!(keys(&format!("{}い", "長".repeat(400))), long);
    assert_eq!(keys("a\\"), format!("{} ", pasted("a\\")));
    assert_eq!((CHAT.erase)(1), b"\x15\x15\x15\x15\x0b\x0b\x0b\x0b");
}

/// As Claude Code 2.1.358 shows them, see section 1.14 of docs/agent-behavior.md.
#[test]
fn a_text_goes_into_the_field_only_where_that_is() {
    let line = "─".repeat(40);
    let field = [&line[..], "❯ ", &line, "  ? for shortcuts"];
    let typed = [&line[..], "❯ Go on.", "  And test it.", &line, ""];
    let long = [
        &format!("─── ↑ 44 more {line}")[..],
        "  row 45",
        "  row 46",
        &line,
    ];
    let dialog = [
        &line[..],
        " Bash command",
        "   make",
        " Do you want to proceed?",
        " ❯ 1. Yes",
        "   2. No",
        "",
        " Esc to cancel",
    ];
    let after_a_line = [&line[..], " Bash command", &line, " ❯ 1. Yes"];
    for (rows, rests) in [
        (&field[..], Look::Rests),
        (&typed, Look::Rests),
        (&long, Look::Rests),
        (&dialog, Look::Other),
        (&after_a_line, Look::Other),
        (&["❯ "], Look::Other),
        (&[&line, &line], Look::Other),
        (&[], Look::Other),
    ] {
        let rows: Vec<_> = rows.iter().map(|&row| row.to_owned()).collect();
        let look = |title| (CHAT.look)(&Shown { rows: &rows, title });
        let works = if rests == Look::Rests {
            Look::Works
        } else {
            rests
        };
        let looks = ["✳ Count", "", "◐ Count", "◑ Count"].map(look);
        assert_eq!(looks, [rests, rests, works, works], "{rows:?}");
    }
}
