use nook_protocol::status::TaskDetails;
use nook_words::{said_by_daemon, say};

use super::item::{Item, ItemId, Show, Tone};
use super::{Section, section};
use crate::asked;
use crate::text::sentence;

pub(super) fn asked_items(details: &TaskDetails, names_accounts: bool) -> Vec<Item> {
    let (name, title) = match &details.issue {
        Some(issue) => (
            format!("#{} {}", issue.number, issue.title),
            say!("Issue #{number}", number = issue.number),
        ),
        None => (asked::name(details), say!("What was asked").to_owned()),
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
        Item::new(
            ItemId::WholeText,
            say!("The whole text for the agent"),
            show,
        )
    }));
    items
}

pub(super) fn issue_now(now: &str) -> Section {
    let title = say!("The issue changed");
    let item = Item {
        title: title.to_owned(),
        ..Item::new(ItemId::IssueNow, sentence(now), Show::Text(sentence(now)))
    };
    section(title, Tone::Waits, vec![item])
}

pub(super) fn issue_not_written(why: &str) -> Section {
    let title = say!("The issue does not have this state");
    let text = format!(
        "{}\n\n{}",
        sentence(&said_by_daemon(why)),
        say!("nook tries again.")
    );
    let item = Item {
        title: title.to_owned(),
        ..Item::new(ItemId::IssueNotWritten, sentence(why), Show::Text(text))
    };
    section(title, Tone::Waits, vec![item])
}
