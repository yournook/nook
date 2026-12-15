//! Error type shared across nook.

use std::path::PathBuf;

use tracing_subscriber::filter::ParseError;

/// An error that nook reports to the user.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The home directory of the current user could not be determined.
    #[error("could not find the home directory")]
    HomeDirNotFound,
    /// The `NOOK_LOG` environment variable could not be read.
    #[error("could not read NOOK_LOG")]
    ReadLogFilter(#[source] std::env::VarError),
    /// The `NOOK_LOG` environment variable holds an invalid filter.
    #[error("invalid NOOK_LOG value {value:?}: {reason}")]
    InvalidLogFilter { value: String, reason: ParseError },
    /// The log file could not be created or opened.
    #[error("could not open the log file {}", path.display())]
    OpenLogFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// A global logger was already installed.
    #[error("could not install the logger")]
    InstallLogger(#[source] tracing::subscriber::SetGlobalDefaultError),
}
