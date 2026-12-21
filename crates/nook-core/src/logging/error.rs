use std::path::PathBuf;

use tracing_subscriber::filter::ParseError;

/// An error about the log of nook itself.
#[derive(Debug, thiserror::Error)]
pub enum LoggingError {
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
