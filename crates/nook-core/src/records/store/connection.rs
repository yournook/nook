//! The connections to the databases of projects, of which a process can have several to one.
//!
//! A process loses all its POSIX locks on a file as soon as it closes any descriptor of it.
//! SQLite knows that and keeps a descriptor open while the process has a lock. But it looks at
//! the locks first and closes the descriptor a moment later (`unixClose`, as of 3.55.0). A
//! connection of another thread that takes its first lock in between has none then, and does not
//! know it. Another process can take itself for the only one that uses the database and delete
//! the WAL, and with it what the connection commits.
//!
//! So a connection is opened and gets its lock while no other one to the same database is closed.
//! In WAL mode it has the lock from then on.

use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use rusqlite::Connection;

use super::lock;

/// What is held while a connection to a database is opened or closed. Each database has its own,
/// so that a disk that hangs holds up only the projects on it.
static TURNS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = LazyLock::new(Mutex::default);

fn turn(path: &Path) -> Arc<Mutex<()>> {
    lock(&TURNS).entry(path.to_owned()).or_default().clone()
}

/// Calls `f` while this process neither opens nor closes the database at `path` elsewhere. `f`
/// must not open or drop a [`SharedConnection`] to it.
pub(super) fn alone<T>(path: &Path, f: impl FnOnce() -> T) -> T {
    let turn = turn(path);
    let _guard = lock(&turn);
    f()
}

/// A connection that is closed only while this process opens no other one to the same database.
#[derive(Debug)]
pub(super) struct SharedConnection {
    /// There until it is dropped.
    conn: Option<Connection>,
    path: PathBuf,
}

impl SharedConnection {
    /// The connection that `open` makes to the database at `path`. The last thing that `open` does
    /// has to be a read in WAL mode, so that the connection has its lock.
    pub(super) fn open<E>(
        path: &Path,
        open: impl FnOnce() -> Result<Connection, E>,
    ) -> Result<Self, E> {
        let conn = Some(alone(path, open)?);
        let path = path.to_owned();
        Ok(Self { conn, path })
    }
}

impl Deref for SharedConnection {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("it is there until the drop")
    }
}

impl DerefMut for SharedConnection {
    fn deref_mut(&mut self) -> &mut Connection {
        self.conn.as_mut().expect("it is there until the drop")
    }
}

impl Drop for SharedConnection {
    fn drop(&mut self) {
        let conn = self.conn.take();
        alone(&self.path, || drop(conn));
    }
}

#[cfg(test)]
mod tests;
