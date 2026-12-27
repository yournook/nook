//! What Codex says in the lines that `codex exec --json` prints.

use serde::Deserialize;

/// One line. Those of other types have no `item`, or one without a text.
#[derive(Debug, Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: String,
    item: Option<Item>,
}

#[derive(Debug, Deserialize)]
struct Item {
    #[serde(rename = "type")]
    kind: String,
    text: Option<String>,
}

/// The last message in `printed`, whose first line can be cut off.
pub(super) fn last(printed: &[u8]) -> Option<String> {
    printed.rsplit(|&byte| byte == b'\n').find_map(message)
}

fn message(line: &[u8]) -> Option<String> {
    let line: Line = serde_json::from_slice(line).ok()?;
    let item = line.item.filter(|_| line.kind == "item.completed")?;
    item.text.filter(|_| item.kind == "agent_message")
}

#[cfg(test)]
mod tests;
