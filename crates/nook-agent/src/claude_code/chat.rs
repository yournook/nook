//! What Claude Code asks a person, and what its record says, see section 1.14 of
//! `docs/agent-behavior.md`.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::SystemTime;

use jiff::Timestamp;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};

use super::hook::operation_of;
use crate::chat::{Call, CallEnd, Called, Chat, Choice, Detail, Item, Noted, Question, Reply};
use crate::{Operation, Told};

pub(super) const CHAT: Chat = Chat {
    records,
    read,
    answer,
    keys,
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

/// A `PermissionRequest`. It has no ID of the call.
#[derive(Debug, Deserialize)]
pub(super) struct Asked {
    cwd: String,
    tool_name: String,
    tool_input: Value,
    #[serde(default)]
    permission_suggestions: Vec<Value>,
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

/// Returns the question and the key of its call.
pub(super) fn question(asked: &Asked) -> Result<(Question, String), String> {
    let (tool, input) = (asked.tool_name.as_str(), &asked.tool_input);
    let question = match tool {
        ASKS => match Questions::deserialize(input) {
            Ok(asks) => Question::Choose {
                items: asks.questions.into_iter().map(item).collect(),
            },
            Err(_) => Question::Unclear {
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
            Question::Permit {
                details,
                operation,
                for_conversation: covers(&asked.permission_suggestions),
            }
        }
    };
    Ok((question, key(tool, input)))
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
fn rules(suggestions: &[Value]) -> Option<Vec<&Value>> {
    let adds = |it: &&Value| it["type"] == "addRules" && it["behavior"] == "allow";
    let adds: Vec<_> = suggestions.iter().filter(adds).collect();
    (!adds.is_empty()).then_some(adds)
}

/// Empty if a part of it is not clear, because nobody may allow what they did not see.
fn covers(suggestions: &[Value]) -> Vec<String> {
    let adds = rules(suggestions).unwrap_or_default();
    let covered = adds.iter().map(|adds| {
        let rules = adds["rules"].as_array()?.iter().map(|rule| {
            let tool = rule["toolName"].as_str()?;
            Some(match &rule["ruleContent"] {
                Value::Null => tool.to_owned(),
                content if tool == "Bash" => content.as_str()?.to_owned(),
                content => format!("{tool}({})", content.as_str()?),
            })
        });
        rules.collect::<Option<Vec<_>>>()
    });
    let covered: Option<Vec<_>> = covered.collect();
    covered.unwrap_or_default().concat()
}

/// The record names a call by an ID, and the question does not. So the two are brought together by
/// what was asked, whatever the order of its fields.
fn key(tool: &str, input: &Value) -> String {
    let text = format!("{tool}\0{}", sorted(input));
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
    let asked: Asked = serde_json::from_slice(input)
        .map_err(|error| format!("what Claude Code asked has an unknown form: {error}"))?;
    let (question, _) = question(&asked)?;
    if !question.is_answered_by(reply) {
        return Err("this is no answer to what Claude Code asked".to_owned());
    }
    let decision = match (reply, &question) {
        (Reply::No { why }, _) => {
            let why = Some(why.trim()).filter(|why| !why.is_empty());
            json!({ "behavior": "deny", "message": why.unwrap_or(NO) })
        }
        (Reply::Choose { items: picked }, Question::Choose { items }) => {
            let answers = items.iter().zip(picked).map(|(item, picked)| {
                let labels = picked
                    .options
                    .iter()
                    .map(|&at| item.options[at].label.as_str());
                let all: Vec<_> = labels.chain(picked.own.as_deref().map(str::trim)).collect();
                (item.text.clone(), Value::from(all.join(", ")))
            });
            let mut input = asked.tool_input.clone();
            input["answers"] = Value::Object(answers.collect::<Map<_, _>>());
            json!({ "behavior": "allow", "updatedInput": input })
        }
        (Reply::Yes { for_conversation }, _) => {
            let mut decision = json!({ "behavior": "allow", "updatedInput": asked.tool_input });
            if *for_conversation {
                let rules = rules(&asked.permission_suggestions).unwrap_or_default();
                let rules = rules.into_iter().map(|rule| {
                    let mut rule = rule.clone();
                    // Others would write it into the settings of the person.
                    rule["destination"] = "session".into();
                    rule
                });
                decision["updatedPermissions"] = rules.collect();
            }
            decision
        }
        (Reply::Choose { .. }, _) => unreachable!("it was checked above"),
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

/// The other lines have another `type`.
#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum Line {
    #[serde(rename = "user")]
    User(Row),
    #[serde(rename = "assistant")]
    Assistant(Row),
    #[serde(rename = "call-started")]
    Started { name: String, input: Value },
    #[serde(other)]
    Other,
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
        Line::Started { name, input } => vec![Noted::Begins {
            key: key(&name, &input),
        }],
        Line::User(row) if row.is_hidden() => Vec::new(),
        Line::Assistant(row) if row.is_hidden() => Vec::new(),
        Line::User(row) => of_person(&row),
        Line::Assistant(row) => of_agent(row),
    }
}

impl Row {
    /// Claude Code wrote it for the model, or a subagent did it.
    fn is_hidden(&self) -> bool {
        self.is_sidechain || self.is_meta || self.is_compact_summary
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

fn of_agent(row: Row) -> Vec<Noted> {
    let at = row.timestamp.map(SystemTime::from);
    let blocks = match row.message.content {
        Content::Text(text) => return vec![Noted::Agent { at, text }],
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
