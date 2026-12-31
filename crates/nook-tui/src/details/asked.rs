//! What a task was asked, and what its issue says by now.

use nook_protocol::status::TaskDetails;

use super::item::{Item, ItemId, Show, Tone};
use super::{Section, section};
use crate::asked;
use crate::text::sentence;

/// What was asked, and the whole text of the last run if Nook added something to it.
pub(super) fn asked_items(details: &TaskDetails, names_accounts: bool) -> Vec<Item> {
    let (name, title) = match &details.issue {
        Some(issue) => (
            format!("#{} {}", issue.number, issue.title),
            format!("Issue #{}", issue.number),
        ),
        None => (asked::name(details), "What was asked".to_owned()),
    };
    let mut items = vec![Item {
        title,
        right: details.agent.clone().unwrap_or_default(),
        ..Item::new(
            ItemId::Asked,
            name,
            Show::Styled(asked::lines(details, names_accounts)),
        )
    }];
    items.extend(asked::whole(details).map(|whole| {
        let show = Show::Text(whole.to_owned());
        Item::new(ItemId::WholeText, "The whole text for the agent", show)
    }));
    items
}

/// How the issue on GitHub differs from what the task got.
pub(super) fn issue_now(now: &str) -> Section {
    let title = "The issue changed";
    let item = Item {
        title: title.to_owned(),
        ..Item::new(ItemId::IssueNow, sentence(now), Show::Text(sentence(now)))
    };
    section(title, Tone::Waits, vec![item])
}

/// Why the issue on GitHub does not have the state of the task.
pub(super) fn issue_not_written(why: &str) -> Section {
    let title = "The issue does not have this state";
    let text = format!("{}\n\nnook tries again.", sentence(why));
    let item = Item {
        title: title.to_owned(),
        ..Item::new(ItemId::IssueNotWritten, sentence(why), Show::Text(text))
    };
    section(title, Tone::Waits, vec![item])
}
