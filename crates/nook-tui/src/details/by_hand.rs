use nook_client::by_hand::in_the_way;
use nook_protocol::by_hand::{CommitBy, CommitLine, NewCommit};
use nook_protocol::status::TaskDetails;
use nook_words::say;

use super::{Item, ItemId, Section, Show, Tone, section};
use crate::text::sentence;

pub(super) fn sections(details: &TaskDetails) -> Vec<Section> {
    let mut all = Vec::new();
    if let Some(found) = &details.task.by_hand {
        let new = found.commits.iter();
        let new = new.map(|commit| item(&commit.line, &sentence(commit.by.describe())));
        all.push(section(
            &sentence(&found.describe()),
            Tone::Waits,
            new.collect(),
        ));
        if found.is_rewritten() {
            let lost = found.lost.iter();
            let lost = lost.map(|line| item(line, say!("Lost if you go on")));
            all.push(section(
                say!("Not in the branch anymore"),
                Tone::Bad,
                lost.collect(),
            ));
        }
    }
    let now = details.worktree_now.as_ref().map_or_default(in_the_way);
    if !now.is_empty() {
        let now = now.iter().map(|said| sentence(said));
        let items = (0..).zip(now).map(|(at, said)| Item {
            title: say!("The worktree when you opened this").to_owned(),
            ..Item::new(ItemId::WorktreeNow(at), said.clone(), Show::Text(said))
        });
        all.push(section(
            say!("In the worktree"),
            Tone::Waits,
            items.collect(),
        ));
    }
    all
}

fn item(line: &CommitLine, right: &str) -> Item {
    let CommitLine {
        hash,
        author,
        subject,
    } = line;
    let text = format!(
        "{}\n{}\n\n{subject}\n\n{right}\n",
        say!("commit {hash}", hash),
        say!("Author: {author}", author),
    );
    let said = line.describe();
    Item {
        title: say!("Commit {hash}", hash = hash.get(..7).unwrap_or(hash)),
        ..Item::new(ItemId::NewCommit(hash.clone()), said, Show::Text(text))
    }
}

/// Empty if the task has no commit but those of the agent.
pub(super) fn made_by(details: &TaskDetails, hash: &str) -> &'static str {
    let by_hand = &details.commits_by_hand;
    let is_it = |commit: &&NewCommit| commit.line.hash == hash;
    match by_hand.iter().find(is_it).map(|commit| commit.by) {
        // Those of the base branch are among them, and nothing says which ones.
        None if details.has_base_commits => say!("Not by hand"),
        _ if by_hand.is_empty() => "",
        Some(CommitBy::Person) => say!("By you"),
        Some(CommitBy::Unknown) => say!("By whom?"),
        Some(CommitBy::Agent) | None => say!("By the agent"),
    }
}
