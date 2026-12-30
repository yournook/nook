use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use super::super::hook::{HOOK, start};
use super::super::sandbox::PROGRAMS;
use super::tools;
use crate::{Arg, Conversation, Sandbox, Start, StartContext, Told};

/// A directory with the programs that the sandbox needs, which is deleted at the end.
struct Programs(PathBuf);

impl Programs {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("nook-lead-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for (program, _) in PROGRAMS {
            fs::write(dir.join(program), "").unwrap();
        }
        Self(dir)
    }

    /// The start of an agent with the settings `own`, and the settings that it gets.
    fn started(&self, own: &Value, is_lead: bool) -> Result<(Start, Value), String> {
        self.started_in(Conversation::New("new"), own, is_lead)
    }

    fn started_in(
        &self,
        conversation: Conversation<'_>,
        own: &Value,
        is_lead: bool,
    ) -> Result<(Start, Value), String> {
        let args = ["--settings".to_owned(), own.to_string()];
        self.started_with(&args, conversation, is_lead)
    }

    fn started_with(
        &self,
        args: &[String],
        conversation: Conversation<'_>,
        is_lead: bool,
    ) -> Result<(Start, Value), String> {
        let sandbox = Sandbox {
            hosts: vec!["crates.io".to_owned()],
            ..Sandbox::default()
        };
        let start = start(&StartContext {
            args,
            sandbox: Some(&sandbox),
            environment: &BTreeMap::from([("PATH".into(), self.0.clone().into())]),
            of_user: None,
            temporary: None,
            worktree: "/copy".as_ref(),
            reads: &["/copy"],
            files: "/n/files".as_ref(),
            nook: "/nook".as_ref(),
            conversation,
            before_end: Some(Duration::from_secs(1)),
            is_lead,
        })?;
        let settings = serde_json::from_str(&start.files[0].1).unwrap();
        Ok((start, settings))
    }
}

impl Drop for Programs {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_lead_keeps_its_arguments_and_the_hosts_of_its_sandbox_and_writes_nowhere() {
    let args = ["--verbose".to_owned()];
    let sandbox = Sandbox {
        write: vec!["/opened".to_owned()],
        hosts: vec!["crates.io".to_owned()],
        localhost: true,
    };
    let (kept, settled) = (super::LEAD.settle)(&args, &sandbox).unwrap();
    assert_eq!(kept, args);
    assert_eq!(settled.write, [""; 0]);
    assert_eq!((settled.hosts, settled.localhost), (sandbox.hosts, true));
}

#[test]
fn a_lead_has_no_tool_that_edits_and_its_commands_cannot_write_in_the_copy() {
    let own = json!({ "permissions": { "allow": ["Edit"], "deny": ["Read(~/.ssh/**)"] } });
    let (start, settings) = Programs::new("edits").started(&own, true).unwrap();
    assert_eq!(
        settings["permissions"],
        json!({
            "allow": [
                "Edit", "mcp__nook_new__add_task", "mcp__nook_new__draft_plan",
                "mcp__nook_new__read_issues", "mcp__nook_new__suggest_tasks",
                "mcp__nook_new__read_stopped_tasks", "mcp__nook_new__take_small_step",
                "Read(//copy/**)",
            ],
            "deny": [
                "Read(~/.ssh/**)", "Edit", "Write", "NotebookEdit", "Edit(//copy/**)",
            ],
        })
    );
    assert_eq!(settings["sandbox"]["enabled"], true);
    assert_eq!(
        settings["sandbox"]["filesystem"],
        json!({ "disabled": false, "allowWrite": [], "denyWrite": ["/", "/copy"] })
    );
    for way_out in ["allowAppleEvents", "allowNestedUserNamespaces"] {
        assert_eq!(settings["sandbox"][way_out], false, "{way_out}");
    }
    assert_eq!(settings["autoMemoryEnabled"], false);
    assert_eq!(start.env["CLAUDE_CODE_DISABLE_AUTO_MEMORY"], "1");
}

/// The tools of a lead whose person names none.
const ALL: &str = "Agent,AskUserQuestion,Bash,Glob,Grep,Read,Task,ToolSearch,WebFetch,WebSearch";

/// Those that `--restricted` leaves of them.
const CLOSED: &str = "Agent,AskUserQuestion,Glob,Grep,Read,Task,ToolSearch,WebSearch";

#[test]
fn a_person_can_take_tools_from_a_lead_and_give_it_no_other() {
    for (user, expected, rest) in [
        ("--model x", ALL, "--model x"),
        ("--tools default", ALL, ""),
        ("--tools Read,Edit,Workflow", "Read", ""),
        ("--tools Read Edit Grep --model x", "Grep,Read", "--model x"),
        ("--tools=Read --model x", "Read", "--model x"),
        // Only the first word belongs to it here.
        ("--tools=Read Grep", "Read", "Grep"),
        ("--tools Read --tools=Bash Grep", "Bash,Read", "Grep"),
        // Behind `--add-dir /x`, the words would be directories.
        (
            "--add-dir /x --tools=Read Greet me --b c",
            "Read",
            "Greet me --add-dir /x --b c",
        ),
        ("--a --tools Read --tools Grep", "Grep,Read", "--a"),
        ("--tools Workflow", "", ""),
        ("--tools", "", ""),
        ("--toolset Read", ALL, "--toolset Read"),
        ("--tools Read -- --tools Grep", "Read", "-- --tools Grep"),
        ("--restricted", CLOSED, "--restricted"),
        ("--restricted --tools default", CLOSED, "--restricted"),
        (
            "--restricted --tools Bash,Read",
            "Bash,Read",
            "--restricted",
        ),
        ("-- --restricted", ALL, "-- --restricted"),
    ] {
        let mut args: Vec<_> = user.split_whitespace().map(str::to_owned).collect();
        assert_eq!(tools(&mut args), ["--tools", expected], "{user}");
        assert_eq!(args.join(" "), rest, "{user}");
    }
    let mut one_word = ["--tools", "Read, Bash"].map(str::to_owned).to_vec();
    assert_eq!(tools(&mut one_word), ["--tools", "Bash,Read"]);
}

#[test]
fn the_tools_that_a_person_names_are_not_given_a_second_time_to_a_lead() {
    let programs = Programs::new("names");
    let args = ["--tools", "Read,Edit"].map(str::to_owned);
    let started = |is_lead| {
        let started = programs.started_with(&args, Conversation::New("new"), is_lead);
        started.unwrap().0.args
    };
    let of_lead = started(true);
    let nook = ["--tools", "Read"].map(|arg| Arg::Nook(arg.to_owned()));
    assert_eq!(of_lead[..2], nook);
    assert!(!of_lead.iter().any(|arg| matches!(arg, Arg::User(_))));
    // An agent of a task has what the person says.
    assert!(started(false).ends_with(&args.map(Arg::User)));
}

/// A turn that no message began could make tasks that nobody asked for.
#[test]
fn a_lead_begins_no_turn_by_itself_whatever_the_settings_say() {
    let own = json!({ "env": { "A": "b", "CLAUDE_CODE_DISABLE_CRON": "0" } });
    let programs = Programs::new("later");
    let (start, settings) = programs.started(&own, true).unwrap();
    assert_eq!(
        settings["env"],
        json!({
            "A": "b",
            "CLAUDE_CODE_DISABLE_CRON": "1",
            "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS": "1",
        })
    );
    assert_eq!(start.env["CLAUDE_CODE_DISABLE_CRON"], "1");
    assert_eq!(start.env["CLAUDE_CODE_DISABLE_BACKGROUND_TASKS"], "1");
    let (_, settings) = programs.started(&own, false).unwrap();
    assert_eq!(settings["env"], own["env"]);
}

#[test]
fn the_sandbox_of_a_lead_opens_nothing_that_the_settings_open_for_tasks() {
    let own = json!({ "sandbox": {
        "excludedCommands": ["docker"],
        "allowAppleEvents": true,
        "allowNestedUserNamespaces": true,
        "filesystem": {
            "disabled": true,
            "allowWrite": ["/mine"],
            "denyRead": ["/secret"],
            "denyWrite": ["/closed"],
        },
        "network": {
            "allowedDomains": ["example.com"],
            "allowLocalBinding": true,
            "allowUnixSockets": ["/a.sock"],
            "allowAllUnixSockets": true,
        },
    } });
    let (_, settings) = Programs::new("opens").started(&own, true).unwrap();
    assert_eq!(
        settings["sandbox"],
        json!({
            "enabled": true,
            "failIfUnavailable": true,
            "allowUnsandboxedCommands": false,
            "autoAllowBashIfSandboxed": false,
            "allowAppleEvents": false,
            "allowNestedUserNamespaces": false,
            "filesystem": {
                "disabled": false,
                "allowWrite": [],
                "denyRead": ["/secret"],
                "denyWrite": ["/closed", "/", "/copy"],
            },
            "network": { "allowedDomains": ["crates.io"], "allowLocalBinding": false },
        })
    );
}

#[test]
fn only_a_lead_asks_with_each_message_and_no_failure_keeps_the_message() {
    let programs = Programs::new("asks");
    let own = json!({ "hooks": { "UserPromptSubmit": [1] } });
    let hooks = |is_lead| {
        let (start, mut settings) = programs.started(&own, is_lead).unwrap();
        assert_eq!(start.env.is_empty(), !is_lead);
        assert_eq!(settings.get("autoMemoryEnabled").is_some(), is_lead);
        settings["hooks"]["UserPromptSubmit"].take()
    };
    assert_eq!(hooks(false), json!([1]));
    // Claude Code takes code 2 for a refusal of the message, and gives the agent what is printed.
    let command = "'/nook' hook claude-code --at-prompt --limit-ms 60000 || echo 'Nook did not \
                   answer, so the copy of the repository that you read may be old. Tell the \
                   person.'";
    let hook = json!({ "type": "command", "command": command, "timeout": 65 });
    assert_eq!(hooks(true), json!([1, { "hooks": [hook] }]));
}

#[test]
fn only_a_lead_tells_of_its_notifications_and_of_a_turn_that_failed() {
    let programs = Programs::new("notifies");
    let own = json!({ "hooks": { "Notification": [1] } });
    let hooks = |is_lead| {
        let mut settings = programs.started(&own, is_lead).unwrap().1;
        settings["hooks"]["Notification"].take()
    };
    assert_eq!(hooks(false), json!([1]));
    let command = "'/nook' hook claude-code";
    let hook = json!({ "type": "command", "command": command, "timeout": 10 });
    assert_eq!(hooks(true), json!([1, { "hooks": [hook] }]));

    for event in ["StopFailure", "Interrupt"] {
        let added = |is_lead| {
            let settings = programs.started(&json!({}), is_lead).unwrap().1;
            settings["hooks"][event].clone()
        };
        assert_eq!(added(false), Value::Null, "{event}");
        assert_eq!(added(true), json!([{ "hooks": [hook] }]), "{event}");
    }
}

/// #615 decides about every other right of a lead.
#[test]
fn only_a_lead_gets_the_tool_for_tasks_from_a_server_with_a_name_that_nobody_else_knows() {
    let programs = Programs::new("tools");
    let id = "0c5f1a52-3f7e-4d6a-9b1e-2a4c6e8f0a1b";
    for conversation in [Conversation::New(id), Conversation::Resumed(id)] {
        let started = |is_lead| programs.started_in(conversation, &json!({}), is_lead);
        let (start, settings) = started(true).unwrap();
        let args: Vec<_> = { start.args.iter() }
            .map(|arg| match arg {
                Arg::Nook(arg) => arg.as_str(),
                Arg::User(arg) => panic!("{arg} is of the user"),
            })
            .collect();
        // It would take what follows it for another file if that was no option.
        assert_eq!(
            args[..6],
            [
                "--tools",
                ALL,
                "--mcp-config",
                "/n/files/servers.json",
                "--settings",
                "/n/files/settings.json"
            ]
        );
        let server = "nook_0c5f1a523f7e4d6a9b1e2a4c6e8f0a1b";
        let (name, servers) = &start.files[1];
        assert_eq!(name, "servers.json");
        assert_eq!(
            serde_json::from_str::<Value>(servers).unwrap(),
            json!({ "mcpServers": { server: {
                "type": "stdio", "command": "/nook", "args": ["lead-tools"],
            } } })
        );
        let tools = [
            "add_task",
            "draft_plan",
            "read_issues",
            "suggest_tasks",
            "read_stopped_tasks",
            "take_small_step",
        ];
        let tools = tools.map(|it| format!("mcp__{server}__{it}"));
        let is_short = |it: &String| it.len() <= 64;
        assert!(tools.iter().all(is_short), "a model takes no longer name");
        let [task, plan, issues, suggest, stopped, step] = tools;
        let allowed = &settings["permissions"]["allow"];
        let expected = json!([
            task,
            plan,
            issues,
            suggest,
            stopped,
            step,
            "Read(//copy/**)"
        ]);
        assert_eq!(*allowed, expected);

        let (start, settings) = started(false).unwrap();
        assert_eq!(start.files.len(), 1);
        assert_eq!(start.args[0], Arg::Nook("--settings".to_owned()));
        let allowed = &settings["permissions"]["allow"];
        assert_eq!(*allowed, json!(["Read(//copy/**)"]));
    }
}

#[test]
fn what_a_lead_is_told_goes_next_to_the_message_with_code_0() {
    let text = "You read \"app\".\nIt is old.";
    let Told {
        code,
        stdout,
        stderr,
    } = HOOK.tell_more.unwrap()(text);
    assert_eq!((code, stderr.as_str()), (0, ""));
    let said: Value = serde_json::from_str(&stdout).unwrap();
    let more = json!({ "hookEventName": "UserPromptSubmit", "additionalContext": text });
    assert_eq!(said, json!({ "hookSpecificOutput": more }));
}
