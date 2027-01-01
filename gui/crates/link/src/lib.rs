//! The encrypted connection between a paired device and the computer of the daemon. See the README
//! for what it protects and what it does not.
//!
//! On the computer, a [`Host`] listens and joins each connection of a device to the Unix socket of
//! the daemon. It reads every line of a device and passes on only what the [`Rights`] of the device
//! allow. On the device, [`pair`] uses a code once, and a [`RemoteComputer`] then opens streams that
//! behave like connections to the socket of the daemon.
//!
//! Every call blocks, and each has a limit.

mod code;
mod device;
mod error;
mod gate;
mod here;
mod host;
mod key;
mod noise;
mod pump;
mod rights;
mod store;
mod words;

pub use code::{Invitation, PairingCode, Qr};
pub use device::{ComputerRecord, RemoteComputer, pair};
pub use error::{Error, Result};
pub use here::computer_name;
pub use host::{Device, Host, HostSettings, State};
pub use key::{PrivateKey, PublicKey};
pub use rights::Rights;

#[cfg(test)]
mod tests;
