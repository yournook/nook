//! The machines whose daemons the UI follows, and every text of the UI that differs with the
//! machine.
//!
//! Two machines can both have a project `app`, a group with the same ID, and a task 3. So the UI
//! knows a project as a [`ProjectKey`] and a group as a [`MachineGroup`]. Only what is sent to a
//! daemon, and the file with what was open last, has the bare name.
//!
//! Without `--host` no text names the machine, and a daemon that is gone is one that does not run
//! here. With `--host` a daemon that is gone is a connection that broke.

use std::ops::{Index, IndexMut};
use std::path::PathBuf;
use std::time::Duration;

use nook_client::Address;
use nook_client::ssh::Host;
use nook_protocol::account::AccountList;
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::GroupId;
use nook_protocol::usage::Usage;
use nook_words::{said_by_daemon, say};

use crate::app::{App, Bottom};
use crate::text::{fit, width};

/// In columns. The commands have the whole name, because they are pasted.
const NAME_WIDTH: usize = 24;

/// In fewer columns, such as beside the list of projects in a narrow window, the reason needs those
/// of the name.
const NAMED_FROM: usize = 50;

fn old() -> &'static str {
    say!("Tasks may be out of date.")
}

#[cfg(test)]
mod tests;

/// Only [`Machines::add`] makes one, and there is no default, so that nothing can be sent to a
/// machine that nobody chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct MachineId(usize);

#[cfg(test)]
impl MachineId {
    pub(crate) const FIRST: Self = Self(0);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectKey {
    pub(crate) machine: MachineId,
    pub(crate) name: ProjectName,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MachineGroup {
    pub(crate) machine: MachineId,
    pub(crate) id: GroupId,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct MachineSpace {
    pub(crate) machine: Machine,
    /// The dialogs show it as `~` and look for repositories there.
    pub(crate) home: Option<PathBuf>,
    /// The repository in which the user started the UI, if it was not registered then. The dialog
    /// that adds a project offers it first.
    pub(crate) started_in: Option<PathBuf>,
    /// `None` without a connection to the daemon.
    pub(crate) usage: Option<Vec<Usage>>,
    pub(crate) accounts: AccountList,
    /// Set once that is worth a notice.
    pub(crate) waits: Option<Duration>,
}

#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Machines(Vec<MachineSpace>);

impl Machines {
    pub(crate) fn add(&mut self, machine: Machine, home: Option<PathBuf>) -> MachineId {
        self.0.push(MachineSpace {
            machine,
            home,
            started_in: None,
            usage: None,
            accounts: AccountList::default(),
            waits: None,
        });
        MachineId(self.0.len() - 1)
    }
}

impl Index<MachineId> for Machines {
    type Output = MachineSpace;

    fn index(&self, id: MachineId) -> &MachineSpace {
        &self.0[id.0]
    }
}

impl IndexMut<MachineId> for Machines {
    fn index_mut(&mut self, id: MachineId) -> &mut MachineSpace {
        &mut self.0[id.0]
    }
}

/// `None` for this machine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Machine(Option<Host>);

impl From<&Address> for Machine {
    fn from(address: &Address) -> Self {
        match address {
            Address::Local(_) => Self(None),
            Address::Ssh(host) => Self(Some(host.clone())),
        }
    }
}

impl Machine {
    pub(crate) fn name_in(&self, room: usize) -> Option<String> {
        let host = self.0.as_ref()?;
        Some(fit(&host.to_string(), room.min(NAME_WIDTH)))
    }

    pub(crate) fn name(&self) -> Option<String> {
        self.name_in(NAME_WIDTH)
    }

    /// `there` gets the name of the other machine.
    fn say(&self, here: &str, there: impl FnOnce(String) -> String) -> String {
        self.name().map_or_else(|| here.to_owned(), there)
    }

    pub(crate) fn place(&self) -> String {
        self.say(say!("your computer"), |name| name)
    }

    /// `text`, which Nook wrote, with its commands as the user calls them for this daemon.
    pub(crate) fn commands_in(&self, text: &str) -> String {
        match &self.0 {
            None => text.to_owned(),
            Some(host) => host.commands_in(text),
        }
    }

    pub(crate) fn repository(&self, room: usize) -> String {
        let there = |name: &str| say!("On {name}: find a repository, or write its path.", name);
        match self.name_in(room.saturating_sub(width(&there("")))) {
            None => {
                say!("A Git repository on this computer. Find it, or write its path.").to_owned()
            }
            Some(name) => there(&name),
        }
    }

    pub(crate) fn in_folder(&self, folder: &str) -> String {
        self.say(&say!("In {folder}:", folder), |name| {
            say!("On {name}, in {folder}:", name, folder)
        })
    }

    pub(crate) fn connecting(&self) -> String {
        let there = |name| say!("Connecting to {name}…", name);
        self.say(say!("Connecting to the nook daemon…"), there)
    }

    /// What matters most is first, because the end of a long reason is cut.
    pub(crate) fn lost(&self, reason: &str, room: usize) -> String {
        let Some((host, name)) = self.0.as_ref().zip(self.name_in(room / 4)) else {
            return self.refused(reason);
        };
        let reason = said_by_daemon(reason);
        let reached = say!("could not reach nook on {host}: {why}", host, why = "");
        let why = reason.strip_prefix(&reached).unwrap_or(&reason);
        // The first row has the name too.
        let says = if room < NAMED_FROM {
            say!("No connection, trying again: {why}.", why)
        } else {
            say!("No connection to {name}, trying again: {why}.", name, why)
        };
        nook_words::sentences([&*says, old()])
    }

    /// The connection works, but the daemon does not follow the project.
    pub(crate) fn refused(&self, reason: &str) -> String {
        let why = said_by_daemon(reason);
        let says = self.say(&say!("Connection lost: {why}.", why), |name| {
            say!("The daemon on {name} says: {why}.", name, why)
        });
        nook_words::sentences([&*says, old()])
    }

    pub(crate) fn not_followed(&self) -> &'static str {
        match self.0 {
            None => say!("Connection lost"),
            Some(_) => say!("Not followed"),
        }
    }

    /// For a warning about a path in it.
    pub(crate) fn home_folder(&self) -> String {
        self.say(say!("your home folder"), |name| {
            say!("your home folder on {name}", name)
        })
    }

    pub(crate) fn other_version_notice(&self) -> String {
        let here = say!(
            "nook was updated and the daemon runs another version. Open nook again. The tasks may be out of date."
        );
        self.say(here, |name| {
            say!("The nook on {name} has another version than this one. Open nook again. The tasks may be out of date.", name)
        })
    }

    /// It stays until the user opens nook again.
    pub(crate) fn other_version(&self) -> String {
        let here =
            say!("nook was updated and the daemon runs another version; leave and open nook again");
        self.say(here, |name| {
            say!(
                "the nook on {name} has another version than this one; leave and open nook again",
                name
            )
        })
    }

    pub(crate) fn no_daemon(&self) -> String {
        let there = |name| say!("no daemon runs on {name}", name);
        self.say(say!("the daemon does not run"), there)
    }

    pub(crate) fn no_answer(&self) -> String {
        let there = |name| say!("the daemon on {name} does not answer", name);
        self.say(say!("the daemon does not answer"), there)
    }

    /// From here, a daemon that went away looks like a network that did.
    pub(crate) fn ended(&self) -> &'static str {
        match self.0 {
            None => say!("the daemon closed the connection"),
            Some(_) => say!("the connection ended"),
        }
    }

    /// On another machine, the user cannot see that no daemon runs. The UI starts none.
    pub(crate) fn nothing_there(&self) -> Option<String> {
        let what = say!("no daemon runs there; open nook again to start it");
        self.0.as_ref().map(|_| what.to_owned())
    }

    fn back(&self) -> Option<Bottom> {
        let name = self.name()?;
        Some(Bottom::done(say!("Connected to {name} again.", name)))
    }
}

impl App {
    pub(crate) fn shown_machine(&self) -> &MachineSpace {
        &self.machines[self.spaces.shown().project.machine]
    }

    pub(crate) fn machine(&self) -> &Machine {
        &self.shown_machine().machine
    }

    /// If something else is said or open, that stays, and this waits.
    pub(crate) fn say_it_is_back(&mut self) {
        let Some(back) = self.machine().back() else {
            return;
        };
        if self.bottom == Bottom::Keys && !self.has_dialog() {
            self.bottom = back;
        } else {
            self.later.get_or_insert(back);
        }
    }

    pub(crate) fn say_it_is_not_back(&mut self) {
        let Some(Bottom::Done { text: back, .. }) = self.machine().back() else {
            return;
        };
        let says_so = |said: &Bottom| matches!(said, Bottom::Done { text, .. } if *text == back);
        if says_so(&self.bottom) {
            self.bottom = Bottom::Keys;
        }
        self.later.take_if(|later| says_so(later));
    }
}
