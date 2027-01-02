//! What Nook has moved out of the worktree of a task and does not delete.

use std::path::PathBuf;

use nook_client::text::{kept_advice, one_line};
use nook_words::say;

use super::{Item, ItemId, Section, Show, Tone, section};

pub(super) fn kept(places: &[PathBuf]) -> Option<Section> {
    let paths: Vec<_> = { places.iter() }
        .map(|place| one_line(&place.to_string_lossy()))
        .collect();
    let first = paths.first()?;
    let item = Item {
        right: paths.len().to_string(),
        title: say!("What nook took out of the worktree and kept").to_owned(),
        ..Item::new(
            ItemId::KeptOutput,
            first.clone(),
            Show::Text(format!("{}\n\n{}\n", paths.join("\n"), kept_advice())),
        )
    };
    Some(section(
        say!("Taken out of the worktree and kept"),
        Tone::Waits,
        vec![item],
    ))
}
