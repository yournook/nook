//! Logging setup driven by the `NOOK_LOG` environment variable.

use std::env::{self, VarError};
use std::fs;
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::LazyLock;
use std::sync::Mutex;

use tracing::Subscriber;
#[cfg(test)]
use tracing::dispatcher::Dispatch;
use tracing::level_filters::LevelFilter;
#[cfg(test)]
use tracing::subscriber::NoSubscriber;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::writer::BoxMakeWriter;

use crate::Error;
use crate::system::private;

const LOG_ENV_VAR: &str = "NOOK_LOG";

/// Where log records are written.
#[derive(Debug)]
pub enum LogSink {
    /// Write to standard error. The default level is `warn`.
    Stderr,
    /// Append to the file at the given path. The default level is `info`.
    File(PathBuf),
}

impl LogSink {
    fn default_level(&self) -> LevelFilter {
        match self {
            Self::Stderr => LevelFilter::WARN,
            Self::File(_) => LevelFilter::INFO,
        }
    }
}

/// Installs the global logger for the given sink.
///
/// The filter comes from `NOOK_LOG`, which accepts the `tracing` env-filter
/// directive syntax such as `debug` or `nook_core=trace`. An unset or empty
/// variable selects the default level of the sink.
///
/// # Errors
///
/// Returns an error if `NOOK_LOG` is invalid, the log file cannot be opened,
/// or a global logger is already installed.
pub fn init(sink: LogSink) -> Result<(), Error> {
    let value = match env::var(LOG_ENV_VAR) {
        Ok(value) => value,
        Err(VarError::NotPresent) => String::new(),
        Err(error) => return Err(Error::failed("could not read NOOK_LOG", error)),
    };
    let subscriber = build_subscriber(sink, &value)?;
    tracing::subscriber::set_global_default(subscriber)
        .map_err(|error| Error::failed("could not install the logger", error))
}

fn build_filter(value: &str, default: LevelFilter) -> Result<EnvFilter, Error> {
    EnvFilter::builder()
        .with_default_directive(default.into())
        .parse(value)
        .map_err(|reason| Error::other(format!("invalid NOOK_LOG value {value:?}: {reason}")))
}

fn build_subscriber(
    sink: LogSink,
    value: &str,
) -> Result<impl Subscriber + Send + Sync + use<>, Error> {
    let filter = build_filter(value, sink.default_level())?;
    let (writer, ansi) = match sink {
        LogSink::Stderr => (
            BoxMakeWriter::new(io::stderr),
            io::stderr().is_terminal() && env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()),
        ),
        LogSink::File(path) => (BoxMakeWriter::new(Mutex::new(open_log_file(&path)?)), false),
    };
    Ok(tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .with_ansi(ansi)
        .finish())
}

fn open_log_file(path: &Path) -> Result<fs::File, Error> {
    let open_error = |source| {
        Error::failed(
            format!("could not open the log file {}", path.display()),
            source,
        )
    };
    private::create_parent(path)
        .and_then(|()| private::file().append(true).open(path))
        .map_err(open_error)
}

/// Lets a test have a log of its own thread, whatever the other tests do.
#[cfg(test)]
pub(crate) fn let_each_thread_log() {
    // With only one subscriber, `tracing` lets the thread that comes to a line first decide for all
    // threads whether it is logged. That can be one of another test, which has none.
    static SECOND: LazyLock<Dispatch> = LazyLock::new(|| Dispatch::new(NoSubscriber::new()));
    LazyLock::force(&SECOND);
}

/// What `work` returns, and what the log of the daemon gets from it.
#[cfg(test)]
pub(crate) fn logged<T>(work: impl FnOnce() -> T) -> (T, String) {
    let_each_thread_log();
    let home = nook_test_support::TempHome::new();
    let path = home.path().join("nook.log");
    let subscriber = build_subscriber(LogSink::File(path.clone()), "").unwrap();
    let returned = tracing::subscriber::with_default(subscriber, work);
    (returned, fs::read_to_string(path).unwrap())
}

#[cfg(test)]
mod tests;
