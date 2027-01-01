use std::io;
use std::path::PathBuf;

pub type Result<T> = std::result::Result<T, Error>;

/// For a person: what is wrong and what to do. None of them contains a key or a code.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("this is not a code of nook; show a new one on the computer, and try again")]
    NotACode,
    #[error("this code is from a newer nook; update this app, and try again")]
    NewerCode,
    /// Also if something in the network has closed the connection, so it proves nothing.
    #[error(
        "the computer did not accept the code, which works once and for five minutes; show a new \
         one there, and try again"
    )]
    CodeNotAccepted,
    #[error(
        "could not reach {computer}; check that it is awake, that nook is open there with devices \
         turned on, and that both are in the same network"
    )]
    Unreachable { computer: String },
    /// Also if something in the network has closed the connection, so it proves nothing, and a
    /// later try can succeed. Nobody should delete a key because of it.
    #[error("{computer} did not accept this device; if it was removed there, pair it again")]
    NotAccepted { computer: String },
    #[error("the connection to {computer} ended; try again")]
    Lost { computer: String },
    #[error("the nook daemon does not run on {computer}; run `nook daemon start` there")]
    NoDaemon { computer: String },
    #[error("the app and the daemon on {computer} do not fit together; update nook there")]
    OtherVersion { computer: String },
    #[error("this device has too many connections to {computer}; try again in a moment")]
    TooMany { computer: String },
    #[error(
        "{computer} could not keep this device; check that its disk is not full, and try again"
    )]
    NotKept { computer: String },
    #[error("devices are turned off; turn them on first")]
    Off,
    /// It holds now, but not after the app was closed. What changes or closes the devices next tries
    /// to save it again.
    #[error(
        "this holds only until the app is closed, because it could not be saved; check that the \
         disk is not full, and try again ({source})"
    )]
    NotSaved { source: Box<Error> },
    #[error("another nook app is open and uses {}; quit it, and try again", dir.display())]
    InUse { dir: PathBuf },
    #[error(
        "another program uses port {port}, which your devices connect to; quit that program, and \
         try again"
    )]
    PortTaken { port: u16 },
    #[error("this device is not in the list anymore")]
    UnknownDevice,
    #[error("this is not a key of a device")]
    NotAKey,
    #[error("{what}: {source}")]
    Io { what: String, source: io::Error },
}

impl Error {
    pub(crate) fn io(what: impl Into<String>) -> impl FnOnce(io::Error) -> Self {
        let what = what.into();
        move |source| Self::Io { what, source }
    }
}
