use std::path::PathBuf;
use std::{error, fmt, io};

use nook_words::say;

pub type Result<T> = std::result::Result<T, Error>;

/// For a person: what is wrong and what to do. None of them contains a key or a code.
#[derive(Debug)]
pub enum Error {
    NotACode,
    NewerCode,
    /// Also if something in the network has closed the connection, so it proves nothing.
    CodeNotAccepted,
    Unreachable {
        computer: String,
    },
    /// Also if something in the network has closed the connection, so it proves nothing, and a
    /// later try can succeed. Nobody should delete a key because of it.
    NotAccepted {
        computer: String,
    },
    Lost {
        computer: String,
    },
    NoDaemon {
        computer: String,
    },
    OtherVersion {
        computer: String,
    },
    TooMany {
        computer: String,
    },
    NotKept {
        computer: String,
    },
    Off,
    /// It holds now, but not after the app was closed. What changes or closes the devices next tries
    /// to save it again.
    NotSaved {
        source: Box<Error>,
    },
    /// No device that they belong to has access anymore.
    TerminalsStay {
        source: io::Error,
    },
    InUse {
        dir: PathBuf,
    },
    PortTaken {
        port: u16,
    },
    UnknownDevice,
    NotAKey,
    Io {
        what: String,
        source: io::Error,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let said = match self {
            Self::NotACode => {
                say!("this is not a code of nook; show a new one on the computer, and try again")
            }
            Self::NewerCode => {
                say!("this code is from a newer nook; update this app, and try again")
            }
            Self::CodeNotAccepted => say!(
                "the computer did not accept the code, which works once and for five minutes; show \
                 a new one there, and try again"
            ),
            Self::Off => say!("devices are turned off; turn them on first"),
            Self::UnknownDevice => say!("this device is not in the list anymore"),
            Self::NotAKey => say!("this is not a key of a device"),
            Self::Unreachable { computer } => &say!(
                "could not reach {computer}; check that it is awake, that nook is open there with \
                 devices turned on, and that both are in the same network",
                computer
            ),
            Self::NotAccepted { computer } => &say!(
                "{computer} did not accept this device; if it was removed there, pair it again",
                computer
            ),
            Self::Lost { computer } => {
                &say!("the connection to {computer} ended; try again", computer)
            }
            Self::NoDaemon { computer } => &say!(
                "the nook daemon does not run on {computer}; run `nook daemon start` there",
                computer
            ),
            Self::OtherVersion { computer } => &say!(
                "the app and the daemon on {computer} do not fit together; update nook there",
                computer
            ),
            Self::TooMany { computer } => &say!(
                "this device has too many connections to {computer}; try again in a moment",
                computer
            ),
            Self::NotKept { computer } => &say!(
                "{computer} could not keep this device; check that its disk is not full, and try \
                 again",
                computer
            ),
            Self::NotSaved { source } => &say!(
                "this holds only until the app is closed, because it could not be saved; check \
                 that the disk is not full, and try again ({error})",
                error = source
            ),
            Self::TerminalsStay { source } => &say!(
                "the access is ended, but a terminal that a device opened can still be open; close \
                 it in nook ({error})",
                error = source
            ),
            Self::InUse { dir } => &say!(
                "another nook app is open and uses {path}; quit it, and try again",
                path = dir.display()
            ),
            Self::PortTaken { port } => &say!(
                "another program uses port {port}, which your devices connect to; quit that \
                 program, and try again",
                port
            ),
            Self::Io { what, source } => &format!("{what}: {source}"),
        };
        f.write_str(said)
    }
}

impl error::Error for Error {
    fn source(&self) -> Option<&(dyn error::Error + 'static)> {
        match self {
            Self::NotSaved { source } => Some(source),
            Self::TerminalsStay { source } | Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl Error {
    pub(crate) fn io(what: impl Into<String>) -> impl FnOnce(io::Error) -> Self {
        let what = what.into();
        move |source| Self::Io { what, source }
    }
}
