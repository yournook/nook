//! A conversation with Claude Code, whose record a test writes.

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::PathBuf;

use nook_agent::{Kind, Message, Said};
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
        let question = Question::Permit {
            operation: Operation::Command {
                command: command.to_owned(),
            },
            details: Vec::new(),
            for_conversation: Vec::new(),
        };
        self.talk.ask(question, key_of(command)).unwrap()
    }

    pub(crate) fn writes(&self, line: &Value) {
        let mut options = OpenOptions::new();
        let file = options.append(true).create(true).open(&self.record);
        writeln!(file.unwrap(), "{line}").unwrap();
    }
}

/// Claude Code writes this line once it begins with the command.
pub(crate) fn begins(command: &str) -> Value {
    json!({
        "type": "call-started", "toolUseId": "t", "name": "Bash", "input": { "command": command },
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

fn key_of(command: &str) -> String {
    use nook_agent::chat::Noted;

    let claude: Kind = "claude-code".parse().unwrap();
    let line = begins(command).to_string();
    match (claude.chat().unwrap().read)(line.as_bytes()).pop() {
        Some(Noted::Begins { key }) => key,
        noted => panic!("it begins nothing: {noted:?}"),
    }
}
