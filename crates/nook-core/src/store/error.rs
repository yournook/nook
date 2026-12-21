use std::path::PathBuf;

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
    #[error("could not access the database {}", path.display())]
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
    /// A stored event could not be read.
    #[error("event {seq} in {} is not valid", path.display())]
    InvalidEvent {
        path: PathBuf,
        seq: u64,
        #[source]
        source: serde_json::Error,
    },
}
