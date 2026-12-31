//! The machines whose daemons the UI follows, and every text of the UI that differs with the
//! machine. A person can open one of them now.
//!
//! Two machines can both have a project `app`, a group with the same ID, and a task 3. So the UI
//! knows a project as a [`ProjectKey`] and a group as a [`MachineGroup`]. Only what is sent to a
//! daemon, and the file with what was open last, has the bare name.
//!
//! Without `--host` the machine is this one. Then no text names it, and a daemon that is gone is one
//! that does not run here. With `--host` the screen names the machine wherever it says where
//! something is or runs, and a daemon that is gone is a connection that broke.

use std::ops::{Index, IndexMut};
use std::path::PathBuf;
use std::time::Duration;

use nook_client::Address;
use nook_client::ssh::Host;
use nook_protocol::account::AccountList;
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::GroupId;
use nook_protocol::usage::Usage;

use crate::app::{App, Bottom};
use crate::text::fit;

/// The most columns of a name, so that a long one leaves room for what is said about it. The
/// commands have the whole name, because they are pasted.
const NAME_WIDTH: usize = 24;

/// The fewest columns in which the notice of a broken connection has the name. In fewer, such as
/// beside the list of projects in a narrow window, the reason needs them.
const NAMED_FROM: usize = 50;

const OLD: &str = "Tasks may be out of date.";

#[cfg(test)]
mod tests;

/// Which machine it is. Only [`Machines::add`] makes one, and there is no default, so that nothing
/// can be sent to a machine that nobody chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct MachineId(usize);

#[cfg(test)]
impl MachineId {
    /// The only machine of most tests.
    pub(crate) const FIRST: Self = Self(0);
}

/// A project of one machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectKey {
    pub(crate) machine: MachineId,
    pub(crate) name: ProjectName,
}

/// A group of projects of one machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MachineGroup {
    pub(crate) machine: MachineId,
    pub(crate) id: GroupId,
}

/// What the UI knows of a machine and of its daemon, apart from the projects.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct MachineSpace {
    pub(crate) machine: Machine,
    /// The home directory, which the dialogs show as `~` and where they look for
    /// repositories.
    pub(crate) home: Option<PathBuf>,
    /// The folder of the repository in which the user started the UI, if it was not
    /// registered then. The dialog that adds a project offers it first.
    pub(crate) started_in: Option<PathBuf>,
    /// What the daemon knows of the usage of each kind of agent, or `None` without a
    /// connection to it.
    pub(crate) usage: Option<Vec<Usage>>,
    /// The accounts, as the daemon told them last.
    pub(crate) accounts: AccountList,
    /// For how long the daemon has not answered, once that is worth a notice.
    pub(crate) waits: Option<Duration>,
}

/// The machines in the order in which they were added.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Machines(Vec<MachineSpace>);

impl Machines {
    /// Adds `machine`, on which `home` is the home directory.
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

/// Where the daemon is: on this machine, or on another one that the user named.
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
    /// The name of another machine, in at most `room` columns.
    pub(crate) fn name_in(&self, room: usize) -> Option<String> {
        let host = self.0.as_ref()?;
        Some(fit(&host.to_string(), room.min(NAME_WIDTH)))
    }

    pub(crate) fn name(&self) -> Option<String> {
        self.name_in(NAME_WIDTH)
    }

    /// `here` for this machine, or else what `there` says with the name of the other one.
    fn say(&self, here: &str, there: impl FnOnce(String) -> String) -> String {
        self.name().map_or_else(|| here.to_owned(), there)
    }

    /// Where an agent works, after "on".
    pub(crate) fn place(&self) -> String {
        self.say("your computer", |name| name)
    }

    /// `text`, which Nook wrote, with its commands as the user calls them for this daemon.
    pub(crate) fn commands_in(&self, text: &str) -> String {
        match &self.0 {
            None => text.to_owned(),
            Some(host) => host.commands_in(text),
        }
    }

    /// Which repository can be added, in `room` columns.
    pub(crate) fn repository(&self, room: usize) -> String {
        const THERE: &str = "On : find a repository, or write its path.";
        match self.name_in(room.saturating_sub(THERE.len())) {
            None => "A Git repository on this computer. Find it, or write its path.".to_owned(),
            Some(name) => format!("On {name}: find a repository, or write its path."),
        }
    }

    /// What is above a command that is run in `folder`.
    pub(crate) fn in_folder(&self, folder: &str) -> String {
        self.say(&format!("In {folder}:"), |name| {
            format!("On {name}, in {folder}:")
        })
    }

    pub(crate) fn connecting(&self) -> String {
        let there = |name| format!("Connecting to {name}…");
        self.say("Connecting to the nook daemon…", there)
    }

    /// That the connection is lost because of `reason`, for a row of `room` columns. What
    /// matters most is first, because the end of a long reason is cut.
    pub(crate) fn lost(&self, reason: &str, room: usize) -> String {
        let Some((host, name)) = self.0.as_ref().zip(self.name_in(room / 4)) else {
            return format!("Connection lost: {reason}. {OLD}");
        };
        let reached = format!("could not reach nook on {host}: ");
        let why = reason.strip_prefix(&reached).unwrap_or(reason);
        // The first row has the name too.
        let to = if room < NAMED_FROM {
            String::new()
        } else {
            format!(" to {name}")
        };
        format!("No connection{to}, trying again: {why}. {OLD}")
    }

    /// That the daemon does not follow the project because of `reason`. The connection works.
    pub(crate) fn refused(&self, reason: &str) -> String {
        let here = format!("Connection lost: {reason}. {OLD}");
        self.say(&here, |name| {
            format!("The daemon on {name} says: {reason}. {OLD}")
        })
    }

    /// The same in the list of projects.
    pub(crate) fn not_followed(&self) -> &'static str {
        match self.0 {
            None => "connection lost",
            Some(_) => "not followed",
        }
    }

    /// The home directory of the daemon, for a warning about a path in it.
    pub(crate) fn home_folder(&self) -> String {
        self.say("your home folder", |name| {
            format!("your home folder on {name}")
        })
    }

    /// The notice that the daemon belongs to another version of nook.
    pub(crate) fn other_version_notice(&self) -> String {
        let here = "nook was updated and the daemon runs another version. \
                    Open nook again. The tasks may be out of date.";
        self.say(here, |name| {
            format!(
                "The nook on {name} has another version than this one. \
                 Open nook again. The tasks may be out of date."
            )
        })
    }

    /// The error of a request that finds a daemon of another version. It stays until the user
    /// opens nook again.
    pub(crate) fn other_version(&self) -> String {
        let here = "nook was updated and the daemon runs another version; leave and open nook \
                    again";
        self.say(here, |name| {
            format!(
                "the nook on {name} has another version than this one; leave and open nook again"
            )
        })
    }

    /// The error of a request that finds no daemon.
    pub(crate) fn no_daemon(&self) -> String {
        let there = |name| format!("no daemon runs on {name}");
        self.say("the daemon does not run", there)
    }

    /// The error of a request to a daemon that says nothing.
    pub(crate) fn no_answer(&self) -> String {
        let there = |name| format!("the daemon on {name} does not answer");
        self.say("the daemon does not answer", there)
    }

    /// Why a subscription ended that nobody refused. From here, a daemon that went away looks
    /// like a network that did.
    pub(crate) fn ended(&self) -> &'static str {
        match self.0 {
            None => "the daemon closed the connection",
            Some(_) => "the connection ended",
        }
    }

    /// Why a try found nothing on another machine, where the user cannot see that no daemon
    /// runs. The UI starts none.
    pub(crate) fn nothing_there(&self) -> Option<String> {
        let what = "no daemon runs there; open nook again to start it";
        self.0.as_ref().map(|_| what.to_owned())
    }

    /// What is said once the connection to another machine is back.
    fn back(&self) -> Option<Bottom> {
        let name = self.name()?;
        Some(Bottom::done(format!("Connected to {name} again.")))
    }
}

impl App {
    /// The machine of the shown project, whose things the screen shows.
    pub(crate) fn shown_machine(&self) -> &MachineSpace {
        &self.machines[self.spaces.shown().project.machine]
    }

    /// Where that is.
    pub(crate) fn machine(&self) -> &Machine {
        &self.shown_machine().machine
    }

    /// Says that the connection to another machine is back. If something else is said or open,
    /// that stays, and this waits.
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

    /// Takes that back, because the connection is lost again.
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
