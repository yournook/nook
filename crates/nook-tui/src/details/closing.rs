//! The rules about a pull request that was closed without a merge: how somebody lets one drop
//! the task, and what they did.

use nook_core::pull_request::WONTFIX;
use nook_core::status::TaskDetails;

use super::{Item, ItemId, Section, Show, Tone, section};

/// How a rule drops the task without the user, in lines. `has_issue` is whether one reads how the
/// issue of the task was closed.
pub(super) fn how_to_drop(has_issue: bool) -> Vec<String> {
    let mut lines = vec![
        "Nook drops the task by itself if".to_owned(),
        format!("  the pull request gets the label \"{WONTFIX}\""),
    ];
    if has_issue {
        lines.push("  or somebody with rights closes its issue as not planned".to_owned());
    }
    lines
}

/// What the rules did, the last one first.
pub(super) fn rules(details: &TaskDetails) -> Option<Section> {
    let rules = details.closing_rules.iter().enumerate().rev();
    let items = rules.map(|(at, report)| {
        let text = report.to_string();
        Item {
            title: "rule about the closed pull request".to_owned(),
            ..Item::new(ItemId::Rule(at), &text, Show::Text(text.clone()))
        }
    });
    let items: Vec<Item> = items.collect();
    let tone = if details.waits_for_a_rule {
        Tone::Waits
    } else {
        Tone::Busy
    };
    (!items.is_empty()).then(|| section("rules about the closed pull request", tone, items))
}
