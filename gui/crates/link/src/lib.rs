//! The encrypted connection between a paired device and the computer of the daemon. See the README
//! for what it protects and what it does not.
//!
//! On the computer, a [`Host`] listens and joins each connection of a device to the Unix socket of
//! the daemon. It reads every line of a device and passes on what it has understood, without what
//! only the computer itself does. On the device, [`pair`] uses a code once, and a
//! [`RemoteComputer`] then opens streams that behave like connections to the socket of the daemon.
//! A computer that is such a device keeps what it is paired with in [`Computers`].
//!
//! Every call blocks, and each has a limit.

mod carried;
mod code;
mod computers;
mod device;
mod error;
mod gate;
mod here;
mod host;
mod key;
mod noise;
mod pump;
mod store;
mod words;

pub use code::{Invitation, PairingCode, Qr};
pub use computers::Computers;
pub use device::{ComputerRecord, RemoteComputer, pair};
pub use error::{Error, Result};
pub use here::computer_name;
pub use host::{Device, Host, HostSettings, State};
pub use key::{PrivateKey, PublicKey};

#[cfg(test)]
mod tests;
