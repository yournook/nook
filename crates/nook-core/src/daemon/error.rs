use std::path::PathBuf;

/// An error about the start of the daemon.
#[derive(Debug, thiserror::Error)]
pub enum DaemonError {
    /// Another daemon holds the lock of the data directory.
    #[error("a nook daemon is already running for {}", dir.display())]
    DaemonAlreadyRunning { dir: PathBuf },
    /// The daemon's lock file could not be created or locked.
    #[error("could not lock {}", path.display())]
    DaemonLock {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The daemon's socket path is longer than a Unix domain socket allows.
    #[error(
        "the socket path {} is {len} bytes long, but the limit is {limit}; \
         use a shorter home directory (set HOME to a shorter path)",
        path.display()
    )]
    SocketPathTooLong {
        path: PathBuf,
        len: usize,
        limit: usize,
    },
    /// The daemon's socket or its directory could not be set up.
    #[error("could not set up the daemon socket {}", path.display())]
    DaemonSocket {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// A handler for `SIGTERM` or `SIGINT` could not be installed.
    #[error("could not install a signal handler")]
    InstallSignalHandler(#[source] std::io::Error),
}
