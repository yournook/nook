//! What Claude Code asks a person, and what its record says, see section 1.14 of
//! `docs/agent-behavior.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use super::hook::operation_of;
use crate::chat::{
    Call, CallEnd, CallKey, Called, Chat, Choice, Covered, Detail, Item, Look, Noted, Question,
    Reply, Shown,
};
use crate::{Asking, Operation, Told};

pub(super) const CHAT: Chat = Chat {
    records,
    read,
    answer,
    keys,
    look,
    erase,
    commands: &['/', '!'],
};

/// Claude Code puts marks around what is pasted if it has more line breaks or about 800
/// characters, and tells the model that somebody else may have written it.
const BREAKS: usize = 2;
const PIECE: usize = 400;

const ASKS: &str = "AskUserQuestion";
const PLANS: &str = "ExitPlanMode";

/// What the agent is told if the person gave no reason.
const NO: &str = "The person said no and gave no reason. Ask them what they want instead.";

fn records(environment: &BTreeMap<OsString, OsString>) -> Option<PathBuf> {
    let set = |name: &str| environment.get(&OsString::from(name)).map(PathBuf::from);
    let home = set("CLAUDE_CONFIG_DIR").or_else(|| Some(set("HOME")?.join(".claude")));
    home.map(|home| home.join("projects"))
}

/// What a `PermissionRequest` has. Another field could say something that the person has to know.
const KNOWN: [&str; 15] = [
    "agent_id",
    "agent_type",
    "context_window",
    "cwd",
    "effort",
    "hook_event_name",
    "model",
    "permission_mode",
    "permission_suggestions",
    "prompt_id",
    "scratchpad_dir",
    "session_id",
    "tool_input",
    "tool_name",
    "transcript_path",
];

/// A `PermissionRequest`. It has no ID of the call.
#[derive(Debug, Deserialize)]
struct Asked {
    cwd: String,
    tool_name: String,
    tool_input: Value,
    #[serde(default)]
    permission_suggestions: Vec<Value>,
}

#[derive(Debug, Deserialize)]
pub(super) struct Subagent {
    agent_id: String,
    #[serde(default)]
    pub(super) agent_type: String,
}

impl Subagent {
    /// A hook names only the record of the conversation that the subagent belongs to.
    pub(super) fn record(&self, conversation: &Path) -> PathBuf {
        let file = format!("agent-{}.jsonl", self.agent_id);
        conversation.with_extension("").join("subagents").join(file)
    }
}

/// Claude Code can show more with a question than these. Such a question is for the terminal.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Questions {
    questions: Vec<Asks>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Asks {
    question: String,
    header: String,
    options: Vec<Labelled>,
    #[serde(default)]
    multi_select: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Labelled {
    label: String,
    #[serde(default)]
    description: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Plan {
    plan: String,
    #[serde(rename = "planFilePath")]
    _file: Option<String>,
}

/// What a `PermissionRequest` asks. It is never an error: somebody has to know that the terminal
/// shows a dialog.
pub(super) fn asking(request: &Value) -> Asking {
    let question = question(request).unwrap_or_else(|_| Question::Unclear {
        text: String::new(),
    });
    let tool = request["tool_name"].as_str().unwrap_or_default();
    let subagent = Subagent::deserialize(request).ok();
    Asking {
        question,
        key: key(tool, &request["tool_input"]),
        subagent: subagent.map(|it| it.agent_type),
    }
}

fn question(request: &Value) -> Result<Question, String> {
    let asked = Asked::deserialize(request)
        .map_err(|error| format!("what Claude Code asked has an unknown form: {error}"))?;
    let (tool, input) = (asked.tool_name.as_str(), &asked.tool_input);
    let mut fields = request.as_object().into_iter().flatten();
    if fields.any(|(name, _)| !KNOWN.contains(&name.as_str())) {
        let (_, text) = operation_of(&asked.cwd, tool, input)?.describe();
        return Ok(Question::Unclear { text });
    }
    Ok(match tool {
        ASKS => match Questions::deserialize(input) {
            Ok(asks) if asks.can_be_told_apart() => Question::Choose {
                items: asks.questions.into_iter().map(item).collect(),
            },
            _ => Question::Unclear {
                text: questions_in(input).join("\n"),
            },
        },
        PLANS => match Plan::deserialize(input) {
            Ok(Plan { plan, .. }) => Question::Plan { text: plan },
            Err(_) => Question::Unclear {
                text: input["plan"].as_str().unwrap_or_default().to_owned(),
            },
        },
        _ => {
            let mut operation = operation_of(&asked.cwd, tool, input)?;
            let details = details(&operation, input);
            if let Operation::Other { input, .. } = &mut operation {
                // It is in the details.
                *input = Value::Null;
            }
            let rules = rules(&asked.permission_suggestions).unwrap_or_default();
            Question::Permit {
                details,
                operation,
                for_conversation: rules.iter().map(covered).collect(),
            }
        }
    })
}

impl Questions {
    /// An answer names the text of its question and the label of an option.
    fn can_be_told_apart(&self) -> bool {
        let differ = |texts: Vec<&str>| {
            let different: BTreeSet<_> = texts.iter().collect();
            different.len() == texts.len()
        };
        let options = |asks: &Asks| differ(asks.options.iter().map(|it| &*it.label).collect());
        differ(self.questions.iter().map(|asks| &*asks.question).collect())
            && self.questions.iter().all(options)
    }
}

fn item(asks: Asks) -> Item {
    Item {
        header: asks.header,
        text: asks.question,
        options: { asks.options.into_iter() }
            .map(|option| Choice {
                label: option.label,
                about: option.description,
            })
            .collect(),
        several: asks.multi_select,
    }
}

fn questions_in(input: &Value) -> Vec<String> {
    let asks = input["questions"].as_array().into_iter().flatten();
    asks.filter_map(|asks| asks["question"].as_str().map(str::to_owned))
        .collect()
}

/// What `operation` does not show of the `input`.
fn details(operation: &Operation, input: &Value) -> Vec<Detail> {
    let (_, shown) = operation.describe();
    let fields = input.as_object().into_iter().flatten();
    let fields = fields.map(|(name, value)| Detail {
        name: name.clone(),
        text: value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned),
    });
    fields.filter(|detail| detail.text != shown).collect()
}

/// A suggestion to allow more of the same. Others change the mode of the agent or open a
/// directory, and nook offers none of them.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AddRules {
    #[serde(rename = "type")]
    _type: String,
    rules: Vec<Rule>,
    #[serde(rename = "behavior")]
    _behavior: String,
    #[serde(rename = "destination")]
    _destination: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Rule {
    tool_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    rule_content: Option<String>,
}

/// `None` if a part of a suggestion is not clear, because nobody may allow what they did not see.
fn rules(suggestions: &[Value]) -> Option<Vec<Rule>> {
    let adds = |it: &&Value| it["type"] == "addRules" && it["behavior"] == "allow";
    let adds = suggestions.iter().filter(adds).map(AddRules::deserialize);
    let adds: Vec<_> = adds.collect::<Result<_, _>>().ok()?;
    Some(adds.into_iter().flat_map(|adds| adds.rules).collect())
}

fn covered(rule: &Rule) -> Covered {
    let content = rule.rule_content.clone();
    let content = content.filter(|content| content != "*");
    match rule.tool_name.as_str() {
        "Bash" => Covered::Commands { rule: content },
        name => Covered::Tool {
            name: name.to_owned(),
            rule: content,
        },
    }
}

/// The fields of the input have another order in the record.
fn key(tool: &str, input: &Value) -> CallKey {
    let purpose = input["description"].as_str();
    CallKey {
        input: hash(&format!("{tool}\0{}", sorted(input))),
        purpose: purpose.map(|purpose| hash(&format!("{tool}\0{purpose}"))),
    }
}

fn hash(text: &str) -> String {
    let hash = Sha256::digest(text.as_bytes());
    hash.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

fn sorted(value: &Value) -> Value {
    match value {
        Value::Array(items) => items.iter().map(sorted).collect(),
        Value::Object(fields) => {
            let fields: BTreeMap<_, _> =
                fields.iter().map(|(name, it)| (name, sorted(it))).collect();
            fields
                .into_iter()
                .map(|(name, it)| (name.clone(), it))
                .collect()
        }
        other => other.clone(),
    }
}

fn answer(input: &[u8], reply: &Reply) -> Result<Told, String> {
    let asked: Value = serde_json::from_slice(input)
        .map_err(|error| format!("what Claude Code asked is not JSON: {error}"))?;
    let question = question(&asked)?;
    if !question.is_answered_by(reply) {
        return Err("this is no answer to what Claude Code asked".to_owned());
    }
    let mut input = asked["tool_input"].clone();
    let decision = match reply {
        Reply::No { why } => {
            let why = Some(why.trim()).filter(|why| !why.is_empty());
            json!({ "behavior": "deny", "message": why.unwrap_or(NO) })
        }
        Reply::Choose { .. } => {
            let answers = question.answers(reply).into_iter();
            let answers = answers.map(|(question, answer)| (question, answer.into()));
            input["answers"] = Value::Object(answers.collect());
            json!({ "behavior": "allow", "updatedInput": input })
        }
        Reply::Yes { for_conversation } => {
            let mut decision = json!({ "behavior": "allow", "updatedInput": input });
            if *for_conversation {
                let suggestions = asked["permission_suggestions"].as_array();
                let rules = suggestions.and_then(|it| rules(it)).unwrap_or_default();
                // Another destination would write them into the settings of the person.
                decision["updatedPermissions"] = json!([{
                    "type": "addRules", "rules": rules, "behavior": "allow",
                    "destination": "session",
                }]);
            }
            decision
        }
    };
    let output = json!({ "hookSpecificOutput": {
        "hookEventName": "PermissionRequest",
        "decision": decision,
    } });
    Ok(Told {
        stdout: format!("{output}\n"),
        ..Told::default()
    })
}

/// In short pieces, so that it counts as typed.
fn keys(text: &str) -> Vec<u8> {
    let mut keys = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        let ends_row = |(at, char): (usize, char)| (char == '\n').then_some(at + 1);
        let rows = rest.char_indices().filter_map(ends_row).nth(BREAKS - 1);
        let piece = rest.char_indices().nth(PIECE).map(|(at, _)| at);
        let end = [rows, piece].into_iter().flatten().min();
        let (piece, after) = rest.split_at(end.unwrap_or(rest.len()));
        let _ = write!(keys, "\x1b[200~{piece}\x1b[201~");
        rest = after;
    }
    if text.ends_with('\\') {
        // An enter would only begin a new row after it.
        keys.push(' ');
    }
    keys.into_bytes()
}

/// Ctrl+u erases what is before the cursor in its row, or joins it with the row before, and ctrl+k
/// does the same with what is after it.
fn erase(rows: usize) -> Vec<u8> {
    let times = 2 * rows + 2;
    [[0x15].repeat(times), [0x0b].repeat(times)].concat()
}

/// Claude Code draws its field between two lines, and a dialog or a menu in place of it. The title
/// has a mark that turns while it works, and stops before a dialog comes.
fn look(shown: &Shown<'_>) -> Look {
    const LINE: &str = "───";
    let mut places = (0..shown.rows.len()).rev();
    let mut line = || places.find(|&at| shown.rows[at].starts_with(LINE));
    let (Some(end), Some(begin)) = (line(), line()) else {
        return Look::Other;
    };
    // Of a long text, it shows the end, and says how much is above.
    let is_cut = shown.rows[begin].contains(" ↑ ");
    let has_field = begin + 1 < end && (is_cut || shown.rows[begin + 1].starts_with('❯'));
    match shown.title.chars().next() {
        _ if !has_field => Look::Other,
        Some('◐' | '◑') => Look::Works,
        _ => Look::Rests,
    }
}

/// The other lines have another `type`.
#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum Line {
    #[serde(rename = "user")]
    User(Row),
    #[serde(rename = "assistant")]
    Assistant(Row),
    #[serde(rename = "call-started")]
    Started(Started),
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Started {
    tool_use_id: String,
    name: String,
    input: Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    timestamp: Option<Timestamp>,
    message: Said,
    #[serde(default)]
    is_sidechain: bool,
    #[serde(default)]
    is_meta: bool,
    #[serde(default)]
    is_compact_summary: bool,
    origin: Option<Origin>,
    permission_decision: Option<Decision>,
    #[serde(default)]
    tool_use_result: Value,
}

#[derive(Debug, Deserialize)]
struct Said {
    content: Content,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Content {
    Text(String),
    Blocks(Vec<Value>),
}

#[derive(Debug, Deserialize)]
struct Origin {
    kind: String,
}

#[derive(Debug, Deserialize)]
struct Decision {
    decision: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Block {
    Text {
        text: String,
    },
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        #[serde(default)]
        is_error: bool,
    },
    Thinking,
    RedactedThinking,
}

fn read(line: &[u8]) -> Vec<Noted> {
    if line.trim_ascii().is_empty() {
        return Vec::new();
    }
    let Ok(line) = serde_json::from_slice::<Line>(line) else {
        return vec![Noted::Unknown { at: None }];
    };
    match line {
        Line::Other => Vec::new(),
        Line::Started(call) => vec![Noted::Begins {
            key: key(&call.name, &call.input),
            id: call.tool_use_id,
        }],
        Line::User(row) if row.is_for_model() => Vec::new(),
        Line::Assistant(row) if row.is_for_model() => Vec::new(),
        Line::User(row) => row.of_conversation(of_person(&row)),
        Line::Assistant(row) => row.of_conversation(of_agent(&row)),
    }
}

impl Row {
    fn is_for_model(&self) -> bool {
        self.is_meta || self.is_compact_summary
    }

    /// A subagent has a record of its own. Nobody talks with it, but what it calls is still a proof.
    fn of_conversation(&self, mut noted: Vec<Noted>) -> Vec<Noted> {
        if self.is_sidechain {
            noted.retain(|it| matches!(it, Noted::Calls { .. } | Noted::Ends { .. }));
        }
        noted
    }

    /// Older records do not say who wrote a prompt. What Claude Code adds by itself begins with a
    /// tag or a bracket.
    fn is_from_person(&self, text: &str) -> bool {
        match &self.origin {
            Some(origin) => origin.kind == "human",
            None => !text.trim_start().starts_with(['<', '[']),
        }
    }
}

fn of_person(row: &Row) -> Vec<Noted> {
    let at = row.timestamp.map(SystemTime::from);
    let person = |text: &str| {
        row.is_from_person(text).then(|| Noted::Person {
            at,
            text: without_marks(text),
        })
    };
    let blocks = match &row.message.content {
        Content::Text(text) => return person(text).into_iter().collect(),
        Content::Blocks(blocks) => blocks,
    };
    let noted = blocks.iter().map(|block| match Block::deserialize(block) {
        Ok(Block::Text { text }) => person(&text),
        Ok(Block::ToolResult {
            tool_use_id,
            is_error,
        }) => Some(Noted::Ends {
            id: tool_use_id,
            end: match &row.permission_decision {
                Some(it) if it.decision == "reject" => CallEnd::Refused,
                _ if is_error => CallEnd::Failed,
                _ => CallEnd::Succeeded,
            },
            allowed: match &row.permission_decision {
                Some(it) => Some(it.decision == "accept"),
                None => (!is_error).then_some(true),
            },
            answers: answers(&row.tool_use_result),
        }),
        _ => Some(Noted::Unknown { at }),
    });
    noted.flatten().collect()
}

fn answers(result: &Value) -> Vec<(String, String)> {
    let answers = result["answers"].as_object().into_iter().flatten();
    answers
        .filter_map(|(question, answer)| Some((question.clone(), answer.as_str()?.to_owned())))
        .collect()
}

/// A long text that was pasted is between two marks for the model.
fn without_marks(text: &str) -> String {
    const MARK: &str = "<pasted_content id=\"";
    let mut plain = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once(MARK) {
        let Some((id, pasted)) = after.split_once("\">\n") else {
            break;
        };
        let end = format!("\n</pasted_content id=\"{id}\">\n");
        let Some((pasted, after)) = pasted.split_once(&end) else {
            break;
        };
        plain.push_str(before.strip_suffix("\n\n").unwrap_or(before));
        if !plain.is_empty() && !plain.ends_with('\n') {
            plain.push('\n');
        }
        plain.push_str(pasted);
        if !after.is_empty() {
            plain.push('\n');
        }
        rest = after;
    }
    plain.push_str(rest);
    plain
}

fn of_agent(row: &Row) -> Vec<Noted> {
    let at = row.timestamp.map(SystemTime::from);
    let blocks = match &row.message.content {
        Content::Text(text) => {
            let text = text.clone();
            return vec![Noted::Agent { at, text }];
        }
        Content::Blocks(blocks) => blocks,
    };
    let noted = blocks.iter().map(|block| match Block::deserialize(block) {
        Ok(Block::Text { text }) => (!text.trim().is_empty()).then_some(Noted::Agent { at, text }),
        Ok(Block::ToolUse { id, name, input }) => Some(Noted::Calls {
            at,
            id,
            call: Call {
                key: key(&name, &input),
                what: called(&name, &input),
            },
        }),
        // It is left out on purpose.
        Ok(Block::Thinking | Block::RedactedThinking) => None,
        _ => Some(Noted::Unknown { at }),
    });
    noted.flatten().collect()
}

fn called(name: &str, input: &Value) -> Called {
    match name {
        ASKS => Called::Question {
            texts: questions_in(input),
        },
        PLANS => Called::Plan {
            text: input["plan"].as_str().unwrap_or_default().to_owned(),
        },
        // The directory in which it works is in another line, and a relative path says enough.
        _ => {
            Called::Operation(
                operation_of("", name, input).unwrap_or_else(|_| Operation::Other {
                    name: name.to_owned(),
                    input: Value::Null,
                }),
            )
        }
    }
}

#[cfg(test)]
mod tests;
