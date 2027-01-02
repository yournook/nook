//! What the settings turn on and off besides what is in `ui.toml`. It is always about the machine
//! where they are open.

use nook_protocol::paths::NookDir;
use nook_words::say;

use super::auto_merge;
use crate::at_login::{AtLogin, State};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Switch {
    AtLogin,
    AutoMerge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Turned {
    pub is_on: bool,
    /// What it does, or why it is not on.
    pub about: &'static str,
}

/// What the switches change.
#[derive(Debug, Clone)]
pub struct Switches {
    pub nook: NookDir,
    /// Or why there is none.
    pub at_login: Result<AtLogin, String>,
}

impl Switch {
    /// In the order of the screen.
    pub const ALL: [Self; 2] = [Self::AtLogin, Self::AutoMerge];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::AtLogin => say!("Start the daemon at login"),
            Self::AutoMerge => auto_merge::name(),
        }
    }
}

impl Switches {
    /// An error says what is wrong, in a sentence without its end.
    pub fn look(&self, switch: Switch) -> Result<Turned, String> {
        match switch {
            Switch::AtLogin => self.at_login.clone()?.look().map(of_login),
            Switch::AutoMerge => auto_merge::look(&self.nook).map(of_merge),
        }
    }

    /// Returns what holds then.
    pub fn turn(&self, switch: Switch, on: bool) -> Result<Turned, String> {
        match switch {
            Switch::AtLogin => self.at_login.clone()?.turn(on).map(of_login),
            Switch::AutoMerge => auto_merge::turn(&self.nook, on).map(of_merge),
        }
    }
}

fn of_login(state: State) -> Turned {
    Turned {
        is_on: state == State::On,
        about: match state {
            State::On | State::Off => say!(
                "Waiting and planned tasks then go on after a restart of this machine, before you open nook."
            ),
            State::Other => say!(
                "Another nook starts at login, or this one with other data. Turn this on to start this one instead."
            ),
        },
    }
}

fn of_merge(is_on: bool) -> Turned {
    Turned {
        is_on,
        about: auto_merge::about(),
    }
}

#[cfg(test)]
mod tests;
