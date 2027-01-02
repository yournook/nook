//! The machines whose nook the app can show, one at a time: this Mac, and those that it is paired
//! with as a phone is.

use std::path::Path;
use std::sync::Arc;

use gpui::{App, Global};
use nook_app_link::{Computers, PublicKey};
use nook_app_model::{LocalDaemon, MachineId, Open};

use crate::nook::{Nook, this_mac};

pub struct Machines {
    here: Arc<dyn Open>,
    /// Or why there are none, such as when another app of nook has them.
    computers: Result<Computers, String>,
}

impl Global for Machines {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub id: MachineId,
    pub name: String,
    /// `None` for this Mac.
    pub computer: Option<PublicKey>,
}

/// For the nook of the person with this home directory.
pub fn start(home: &Path, cx: &mut App) {
    // Apart from the devices that use this Mac, and agents may not write there either.
    let files = home.join(".nook/computers");
    start_with(Arc::new(LocalDaemon::new(home)), &files, cx);
}

pub fn start_with(here: Arc<dyn Open>, files: &Path, cx: &mut App) {
    let computers = Computers::open(files).map_err(|error| error.to_string());
    cx.set_global(Machines { here, computers });
}

pub fn computers(cx: &App) -> Result<Computers, String> {
    cx.global::<Machines>().computers.clone()
}

#[must_use]
pub fn all(cx: &App) -> Vec<Named> {
    let here = Named {
        id: MachineId::this_computer(),
        name: this_mac().to_owned(),
        computer: None,
    };
    let others = computers(cx).map_or_else(|_| Vec::new(), |computers| computers.all());
    let others = others.into_iter().map(|record| Named {
        id: id_of(record.key),
        name: record.name,
        computer: Some(record.key),
    });
    std::iter::once(here).chain(others).collect()
}

/// The same that a phone knows it by.
#[must_use]
pub fn id_of(computer: PublicKey) -> MachineId {
    MachineId(computer.to_string())
}

/// As it is called now. That of this Mac is in the chosen language.
#[must_use]
pub fn name_of(id: &MachineId, cx: &App) -> String {
    let named = all(cx).into_iter().find(|it| it.id == *id);
    named.map_or_else(String::new, |it| it.name)
}

/// Whether the app shows the nook of this Mac.
#[must_use]
pub fn is_here(cx: &App) -> bool {
    Nook::read(cx).snapshot().machine == MachineId::this_computer()
}

/// Returns whether there is such a machine. What is open may not be about another one.
pub fn show(id: &MachineId, cx: &mut App) -> bool {
    let Some(machine) = all(cx).into_iter().find(|it| it.id == *id) else {
        return false;
    };
    let way: Arc<dyn Open> = match machine.computer {
        None => Arc::clone(&cx.global::<Machines>().here),
        Some(key) => {
            let computers = computers(cx).ok();
            let Some(way) = computers.and_then(|computers| computers.way_to(key)) else {
                return false;
            };
            Arc::new(way)
        }
    };
    let nook = Nook::of(cx);
    nook.update(cx, |nook, cx| {
        nook.turn_to(machine.id, &machine.name, way, cx);
    });
    true
}

#[cfg(test)]
pub(crate) mod tests;
