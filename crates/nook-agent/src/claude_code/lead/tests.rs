use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use super::super::hook::{HOOK, start};
use super::super::sandbox::PROGRAMS;
use crate::{Conversation, Sandbox, Start, StartContext, Told};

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
        let sandbox = Sandbox {
            hosts: vec!["crates.io".to_owned()],
            ..Sandbox::default()
        };
        let start = start(&StartContext {
            args: &["--settings".to_owned(), own.to_string()],
            sandbox: Some(&sandbox),
            environment: &BTreeMap::from([("PATH".into(), self.0.clone().into())]),
            of_user: None,
            temporary: None,
            worktree: "/copy".as_ref(),
            reads: &["/copy"],
            files: "/n/files".as_ref(),
            nook: "/nook".as_ref(),
            conversation: Conversation::New("new"),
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
fn a_lead_has_no_tool_that_edits_and_its_commands_cannot_write_in_the_copy() {
    let own = json!({ "permissions": { "allow": ["Edit"], "deny": ["Read(~/.ssh/**)"] } });
    let (start, settings) = Programs::new("edits").started(&own, true).unwrap();
    assert_eq!(
        settings["permissions"],
        json!({
            "allow": ["Edit", "Read(//copy/**)"],
            "deny": ["Read(~/.ssh/**)", "Edit", "Write", "NotebookEdit", "Edit(//copy/**)"],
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
    let off = ("CLAUDE_CODE_DISABLE_AUTO_MEMORY".into(), "1".into());
    assert_eq!(start.env, BTreeMap::from([off]));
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
