//! The rules about a pull request that was closed without a merge: how somebody lets one drop
//! the task or have it done again, what keeps them from it, and what they did.

use nook_core::pull_request::{CloseRule, DropRule, RETRY, WONTFIX};
use nook_core::status::TaskDetails;

use super::{Item, ItemId, Section, Show, Tone, section};

/// How one of `rules` drops the task without the user, in lines, and which of them does not any
/// more. Nothing if there is none.
pub(super) fn how_to_drop(rules: &[DropRule]) -> Vec<String> {
    let mut ways = Vec::new();
    let mut refused = Vec::new();
    for DropRule {
        rule,
        refused: was_refused,
    } in rules
    {
        let (way, what) = match rule {
            CloseRule::Label => (
                format!("the pull request gets the label \"{WONTFIX}\""),
                format!("for the label \"{WONTFIX}\""),
            ),
            CloseRule::IssueNotPlanned { .. } => (
                "somebody with rights closes its issue as not planned".to_owned(),
                "for its issue".to_owned(),
            ),
            // It drops nothing.
            CloseRule::Retry => continue,
        };
        if *was_refused {
            refused.push(what);
        } else {
            ways.push(way);
        }
    }
    let mut lines = Vec::new();
    if let Some((first, others)) = ways.split_first() {
        lines.push("Nook drops the task by itself if".to_owned());
        lines.push(format!("  {first}"));
        lines.extend(others.iter().map(|way| format!("  or {way}")));
    }
    if !refused.is_empty() {
        let refused = refused.join(" and ");
        lines.push(format!("The drop {refused} was refused"));
        lines.push("  Nook does not try it again, but D drops the task".to_owned());
    }
    lines
}

/// How somebody has the task done again without the user, in lines.
pub(super) fn how_to_do_again() -> [String; 2] {
    [
        "Nook does the task again by itself if".to_owned(),
        format!("  somebody with rights writes the comment \"{RETRY}\""),
    ]
}

/// What keeps the rules from deciding now, and then what they did, the last one first.
pub(super) fn rules(details: &TaskDetails) -> Option<Section> {
    let item = |id, text: String| Item {
        title: "rule about the closed pull request".to_owned(),
        ..Item::new(id, &text, Show::Text(text.clone()))
    };
    let put_off = details.rule_put_off.iter();
    let put_off = put_off.map(|why| item(ItemId::RulePutOff, why.clone()));
    let rules = details.closing_rules.iter().enumerate().rev();
    let rules = rules.map(|(at, report)| item(ItemId::Rule(at), report.to_string()));
    let items: Vec<Item> = put_off.chain(rules).collect();
    let tone = if details.drop_rules.is_empty() {
        Tone::Busy
    } else {
        Tone::Waits
    };
    (!items.is_empty()).then(|| section("rules about the closed pull request", tone, items))
}

#[cfg(test)]
mod tests;
