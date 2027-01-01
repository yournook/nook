//! What the two sides say to each other before and beside the protocol of the daemon.

use nook_protocol::text::is_invisible;
use serde::{Deserialize, Serialize};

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
        rights: Rights,
        /// Where the computer can be reached now.
        hosts: Vec<String>,
    },
    Paired {
        name: String,
        rights: Rights,
    },
    Refused(Why),
}

/// An app from before every device could do everything reads this word, and hides what it does not
/// allow. It goes with #718, when both sides are installed anew.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Rights {
    Everything,
    /// Such an app on the computer says it, and still refuses the rest.
    #[serde(other)]
    Less,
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
