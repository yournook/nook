//! What Nook has moved out of the worktree of a task and does not delete, as the details show it.

use std::path::PathBuf;

use nook_client::text::{KEPT_ADVICE, one_line};

use super::{Item, ItemId, Section, Show, Tone, section};

/// The section about these `places`, if there are any.
pub(super) fn kept(places: &[PathBuf]) -> Option<Section> {
    let paths: Vec<_> = { places.iter() }
        .map(|place| one_line(&place.to_string_lossy()))
        .collect();
    let first = paths.first()?;
    let item = Item {
        right: paths.len().to_string(),
        title: "What nook took out of the worktree and kept".to_owned(),
        ..Item::new(
            ItemId::KeptOutput,
            first.clone(),
            Show::Text(format!("{}\n\n{KEPT_ADVICE}\n", paths.join("\n"))),
        )
    };
    Some(section(
        "Taken out of the worktree and kept",
        Tone::Waits,
        vec![item],
    ))
}
