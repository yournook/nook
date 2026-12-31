//! What is seldom needed in the details of a task, behind one item.

use super::{Details, Item, ItemId, Section, Show, Tone, section};
use crate::text::sentence;

impl Section {
    /// The same, behind [`more`](Details::shown).
    pub(super) fn seldom(self) -> Self {
        Self {
            is_seldom: true,
            ..self
        }
    }
}

impl Details {
    /// The sections in the list. Those that are seldom needed are there once the user opened the
    /// item that stands for them.
    pub(crate) fn shown(&self) -> impl Iterator<Item = &Section> {
        let is_shown = |section: &&Section| self.more.is_none() || !section.is_seldom;
        self.sections.iter().filter(is_shown).chain(&self.more)
    }

    /// Puts what is seldom needed behind its item, unless the user opened that, or has chosen
    /// something there.
    pub(super) fn fold(&mut self) {
        let seldom: Vec<&Section> = { self.sections.iter() }
            .filter(|section| section.is_seldom)
            .collect();
        let ids = seldom.iter().flat_map(|it| &it.items).map(|item| &item.id);
        let ids: Vec<&ItemId> = ids.collect();
        self.shows_more |= self.chosen.as_ref().is_some_and(|it| ids.contains(&it));
        // For one item, it would only take the place of that.
        self.more = (!self.shows_more && ids.len() > 1).then(|| more(&seldom));
    }

    /// Shows what is behind the chosen item, if that is the one that stands for the rest. Returns
    /// whether it is.
    pub(crate) fn show_more(&mut self) -> bool {
        if self.current().is_none_or(|item| item.id != ItemId::More) {
            return false;
        }
        let mut seldom = self.sections.iter().filter(|section| section.is_seldom);
        let first = seldom.find_map(|section| section.items.first());
        self.chosen = first.map(|item| item.id.clone());
        self.fold();
        true
    }
}

/// The section with the item that stands for the `seldom` ones.
fn more(seldom: &[&Section]) -> Section {
    // What follows the name of a heading counts something.
    let name = |section: &&Section| section.title.split("  ").next().map(str::to_owned);
    let names: Vec<String> = seldom.iter().filter_map(name).collect();
    let names = sentence(&names.join(", ").to_lowercase());
    let lines = seldom.iter().flat_map(|section| {
        let items = section
            .items
            .iter()
            .map(|item| format!("  {}\n", item.text));
        std::iter::once(format!("{}\n", section.title)).chain(items)
    });
    let text = lines.collect();
    let item = Item {
        title: "More".to_owned(),
        ..Item::new(ItemId::More, names, Show::Text(text))
    };
    section("More", Tone::Busy, vec![item])
}
