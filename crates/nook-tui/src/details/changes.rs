use nook_protocol::commits::TaskCommit;
use nook_protocol::event::DiffSummary;
use nook_protocol::status::TaskDetails;
use nook_words::say;

use super::heading;
use super::item::{Item, ItemId, Show, Tone};
use super::{Details, Section, by_hand, section};
use crate::patch::counts_of;
use crate::reader::{Results, Source};

/// The commits after the one that was checked before, if the agent was to fix something in the last
/// run and the gates ran.
pub(super) fn fixed(results: &Results) -> &[TaskCommit] {
    let details = &results.details;
    let is_fix = { details.agent_runs.last() }
        .is_some_and(|run| !run.fix.is_empty() && run.run == details.checked_run());
    let run = details.checked_run();
    let mut earlier = details.checks.iter().rev().filter(|check| check.run < run);
    let (true, Some(before), Ok(commits)) = (is_fix, earlier.next(), &results.commits) else {
        return &[];
    };
    let at = commits
        .iter()
        .position(|commit| commit.hash == before.result.commit);
    at.map_or(&[], |at| &commits[at + 1..])
}

/// The last `fixed` ones have a section of their own.
pub(super) fn commits(results: &Results, details: &TaskDetails, fixed: usize) -> Section {
    let commits = match &results.commits {
        Ok(commits) => &commits[..commits.len() - fixed],
        Err(error) => {
            return section(
                &heading(say!("Commits"), Some(error)),
                Tone::Bad,
                Vec::new(),
            );
        }
    };
    let title = match commits.len() {
        0 => heading(say!("Commits"), Some(say!("none"))),
        count => heading(say!("Commits"), Some(count)),
    };
    section(&title, Tone::Busy, commit_items(commits, details))
}

pub(super) fn commit_items(commits: &[TaskCommit], details: &TaskDetails) -> Vec<Item> {
    let base = details.diff.as_ref().map_or("", |diff| &diff.base_commit);
    let items = commits.iter().map(|commit| {
        let short = commit.hash.get(..7).unwrap_or(&commit.hash);
        let subject = commit.message.lines().next().unwrap_or_default();
        let source = Source::Commit {
            base: base.to_owned(),
            commit: commit.clone(),
        };
        Item {
            right: by_hand::made_by(details, &commit.hash).to_owned(),
            title: say!("Commit {hash}", hash = short),
            ..Item::new(
                ItemId::Commit(commit.hash.clone()),
                format!("{short} {subject}"),
                Show::Read(source),
            )
        }
    });
    items.collect()
}

pub(super) fn changes(details: &TaskDetails, diff: &DiffSummary) -> Section {
    let files = diff.files.iter().map(|file| Item {
        right: counts_of(file.added, file.deleted),
        ..Item::new(
            ItemId::File(file.path.clone()),
            &file.path,
            patch_of(details, &file.path),
        )
    });
    let title = match diff.files.len() {
        0 => heading(say!("Changes"), Some(say!("none"))),
        count => heading(
            say!("Changes"),
            Some(say!(one "{count} file", many "{count} files", count = count)),
        ),
    };
    section(&title, Tone::Busy, files.collect())
}

impl Details {
    /// Such as `+2 -1`, if the chosen item shows what changed in a file.
    pub(crate) fn counts(&self) -> Option<String> {
        let Show::Read(Source::File { path, .. }) = &self.current()?.show else {
            return None;
        };
        let diff = self.reading.results.as_ref()?.details.diff.as_ref()?;
        let file = diff.files.iter().find(|file| file.path == *path)?;
        Some(counts_of(file.added, file.deleted))
    }
}

pub(super) fn patch_of(details: &TaskDetails, path: &str) -> Show {
    match (&details.diff, &details.commit) {
        (Some(diff), Some(commit)) => Show::Read(Source::File {
            base: diff.base_commit.clone(),
            commit: commit.clone(),
            path: path.to_owned(),
        }),
        _ => Show::Text(say!("No commit was recorded.").to_owned()),
    }
}
