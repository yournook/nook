use std::path::{Path, PathBuf};

use rusqlite::ErrorCode;

/// An error about the database of a project.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The database file or its directory could not be created.
    #[error("could not create {}", path.display())]
    CreateDatabase {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// SQLite reported an error.
    #[error("could not access the database {}{}", path.display(), if_unreadable(source, path))]
    Database {
        path: PathBuf,
        #[source]
        source: rusqlite::Error,
    },
    /// The database was written by a newer nook.
    #[error(
        "the database {} has schema version {version}, but this nook supports up to \
         {supported}; upgrade nook",
        path.display()
    )]
    DatabaseTooNew {
        path: PathBuf,
        version: u32,
        supported: u32,
    },
    /// The file is a database of another program.
    #[error("the database {} was not made by nook{}", path.display(), start_again(path))]
    ForeignDatabase { path: PathBuf },
    /// A stored event could not be read.
    #[error("event {seq} in {} is not valid{}", path.display(), start_again(path))]
    InvalidEvent {
        path: PathBuf,
        seq: u64,
        #[source]
        source: serde_json::Error,
    },
}

/// The advice about an error that trying again does not end, or nothing for another one,
/// such as a full disk.
fn if_unreadable(source: &rusqlite::Error, database: &Path) -> String {
    let is_unreadable = matches!(
        source.sqlite_error_code(),
        Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt)
    ) || matches!(source, rusqlite::Error::FromSqlConversionFailure(..));
    if is_unreadable {
        start_again(database)
    } else {
        String::new()
    }
}

/// The whole directory is moved, because SQLite would use the other files of the old
/// database for a new one, and the logs in it are those of the old tasks.
fn start_again(database: &Path) -> String {
    let dir = database.parent().unwrap_or(database);
    format!(
        "; to start again without its tasks, run `nook daemon stop` and move {} away, which leaves \
         every branch",
        dir.display()
    )
}
