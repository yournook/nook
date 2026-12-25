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
mod tests {
    use serde_json::json;

    use crate::Adapter as _;
    use crate::codex::Codex;

    fn line(kind: &str, item: &str, text: &str) -> String {
        json!({ "type": kind, "item": { "id": "item_1", "type": item, "text": text } }).to_string()
    }

    #[test]
    fn the_last_message_is_the_last_complete_item_of_the_agent() {
        let said = |text| line("item.completed", "agent_message", text);
        let printed = [
            said("first"),
            said("a\n\"b\""),
            line("item.started", "agent_message", "not yet"),
            line("item.completed", "reasoning", "a thought"),
            json!({ "type": "item.completed", "item": { "type": "agent_message" } }).to_string(),
            json!({ "type": "turn.completed", "usage": {} }).to_string(),
        ];
        let last = |printed: &str| Codex.last_message(printed.as_bytes());
        assert_eq!(last(&printed.join("\n")).as_deref(), Some("a\n\"b\""));
        assert_eq!(
            last(&(printed.join("\n") + "\n")).as_deref(),
            Some("a\n\"b\"")
        );
        assert_eq!(last(&printed[2..].join("\n")), None);
        for no_json in ["", "Done.", &said("cut")[1..]] {
            assert_eq!(last(no_json), None, "{no_json}");
        }
    }
}
