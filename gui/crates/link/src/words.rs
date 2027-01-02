//! What the two sides say to each other before and beside the protocol of the daemon.

use nook_protocol::text::is_invisible;
use serde::{Deserialize, Serialize};

use crate::Chosen;

/// The first message of a device after the handshake. That it can be read proves that the device is
/// there now, and nothing happens for it before.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FromDevice {
    Open,
    Pair { name: String },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FromComputer {
    Opened {
        name: String,
        /// Where the computer can be reached now.
        hosts: Vec<String>,
        /// `None` from an app that does not tell it yet.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chosen: Option<Chosen>,
    },
    Paired {
        name: String,
    },
    Refused(Why),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Why {
    NoDaemon,
    OtherVersion,
    TooMany,
    /// The device could not be written down.
    NotKept,
}

/// The other side chose the name, and a person reads it in a list and in questions.
pub(crate) fn clean_name(name: &str, without: &str) -> String {
    const LONGEST: usize = 60;
    let shown = name
        .chars()
        .map(|it| if it.is_whitespace() { ' ' } else { it });
    let shown = shown.filter(|it| !it.is_control() && !is_invisible(*it));
    let cut: String = shown.take(LONGEST).collect();
    match cut.trim() {
        "" => without.to_owned(),
        name => name.to_owned(),
    }
}
