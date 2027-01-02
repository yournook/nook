//! A conversation with Claude Code, whose record a test writes.

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use nook_agent::chat::{CallKey, Noted};
use nook_agent::{Asking, Kind, Message, Said};
use nook_protocol::chat::Question;
use nook_protocol::operation::Operation;
use nook_test_support::TempHome;
use serde_json::{Value, json};

use super::{AsksPerson, Talk};
use crate::run::terminal::Terminal;
use crate::system::environment::Environment;

pub(crate) struct Conversation {
    pub(crate) talk: Talk,
    pub(crate) record: PathBuf,
    pub(crate) home: TempHome,
}

impl Conversation {
    /// It waits for its person.
    pub(crate) fn new(talk: Talk) -> Self {
        let home = TempHome::new();
        let records = home.path().join(".claude/projects/app");
        fs::create_dir_all(&records).unwrap();
        let claude: Kind = "claude-code".parse().unwrap();
        let variables = [("HOME", home.path().to_str().unwrap())];
        talk.begin(claude.chat(), &Environment::from_iter(variables));
        let conversation = Self {
            talk,
            record: records.canonicalize().unwrap().join("s.jsonl"),
            home,
        };
        conversation.says(Said::Started);
        conversation
    }

    pub(crate) fn in_terminal(terminal: &Terminal) -> Self {
        Self::new(terminal.talk.clone())
    }

    pub(crate) fn says(&self, said: Said) {
        self.talk.hear(&Message {
            session: Some("s".to_owned()),
            transcript: Some(self.record.clone()),
            can_be_told: false,
            said,
        });
    }

    pub(crate) fn is_prompted(&self, text: &str) {
        self.says(Said::Prompted {
            text: text.to_owned(),
        });
    }

    pub(crate) fn ends_turn(&self, is_broken_off: bool) {
        self.says(Said::TurnEnded { is_broken_off });
    }

    /// Asks for the permission to run `command`.
    pub(crate) fn asks(&self, command: &str) -> AsksPerson {
        self.asks_from(command, None)
    }

    /// The same of a subagent, which writes into [`Conversation::record_of_subagent`].
    pub(crate) fn subagent_asks(&self, command: &str) -> AsksPerson {
        self.asks_from(command, Some("general-purpose".to_owned()))
    }

    pub(crate) fn record_of_subagent(&self) -> PathBuf {
        let records = self.record.with_extension("").join("subagents");
        fs::create_dir_all(&records).unwrap();
        records.join("agent-a1.jsonl")
    }

    fn asks_from(&self, command: &str, subagent: Option<String>) -> AsksPerson {
        let question = Question::Permit {
            operation: Operation::Command {
                command: command.to_owned(),
            },
            details: Vec::new(),
            for_conversation: Vec::new(),
        };
        let record = match subagent {
            Some(_) => self.record_of_subagent(),
            None => self.record.clone(),
        };
        let asking = Asking {
            question,
            key: key_of(command),
            subagent,
        };
        self.talk.ask(asking, Some(&record)).unwrap()
    }

    pub(crate) fn writes(&self, line: &Value) {
        write(&self.record, line);
    }
}

pub(crate) fn write(record: &Path, line: &Value) {
    let mut options = OpenOptions::new();
    let file = options.append(true).create(true).open(record);
    writeln!(file.unwrap(), "{line}").unwrap();
}

/// Claude Code writes this line once it begins with the command.
pub(crate) fn begins(command: &str) -> Value {
    begins_as("t", command)
}

pub(crate) fn begins_as(id: &str, command: &str) -> Value {
    json!({
        "type": "call-started", "toolUseId": id, "name": "Bash", "input": { "command": command },
    })
}

pub(crate) fn said(from: &str, text: &str) -> Value {
    json!({
        "type": from, "origin": { "kind": "human" },
        "message": { "content": [{ "type": "text", "text": text }] },
    })
}

pub(crate) fn calls(id: &str, command: &str) -> Value {
    let input = json!({ "command": command });
    let call = json!({ "type": "tool_use", "id": id, "name": "Bash", "input": input });
    json!({ "type": "assistant", "message": { "content": [call] } })
}

pub(crate) fn ends(id: &str) -> Value {
    let result = json!({ "type": "tool_result", "tool_use_id": id, "content": "" });
    json!({ "type": "user", "message": { "content": [result] } })
}

/// As when somebody said no to it.
pub(crate) fn is_refused(id: &str) -> Value {
    let result =
        json!({ "type": "tool_result", "tool_use_id": id, "content": "", "is_error": true });
    json!({
        "type": "user", "message": { "content": [result] },
        "permissionDecision": { "decision": "reject" },
    })
}

fn key_of(command: &str) -> CallKey {
    let claude: Kind = "claude-code".parse().unwrap();
    let line = begins(command).to_string();
    match (claude.chat().unwrap().read)(line.as_bytes()).pop() {
        Some(Noted::Begins { key, .. }) => key,
        noted => panic!("it begins nothing: {noted:?}"),
    }
}
