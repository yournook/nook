//! Whether this nook can read the databases that are there, which one of another version may
//! have changed.

use rusqlite::{Connection, OpenFlags};

use super::{InDatabase as _, version_of};
use crate::Error;
use crate::paths::NookDir;
use crate::project::Registry;

/// Fails if this nook cannot read the database of a project. Changes none of them, also not
/// one that [`EventStore::open`](super::EventStore::open) would give its own version.
///
/// # Errors
///
/// Fails if a newer nook has changed a database, and if one or the registry cannot be read.
pub fn ensure_readable(nook: &NookDir) -> Result<(), Error> {
    for project in Registry::load(nook)?.projects() {
        let path = nook.database(&project.name);
        // A project without a task may have none yet.
        if !path.exists() {
            continue;
        }
        let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY);
        version_of(&conn.in_db(&path)?, &path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use nook_test_support::{TempHome, TestRepo};
    use rusqlite::Connection;

    use super::ensure_readable;
    use crate::paths::NookDir;
    use crate::project::ProjectName;
    use crate::store::{EventStore, OLDEST, VERSION};

    #[test]
    fn a_database_is_readable_up_to_the_own_version_and_is_not_changed() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        ensure_readable(&nook).unwrap();
        for name in ["app", "web"] {
            let repo = TestRepo::init(home.path().join(name));
            home.register_project(name, repo.path());
        }
        ensure_readable(&nook).unwrap();
        let web: ProjectName = "web".parse().unwrap();
        assert!(!nook.database(&web).exists(), "none was created");

        drop(EventStore::open(&nook, &web).unwrap());
        for (version, is_readable) in [(VERSION, true), (OLDEST, true), (VERSION + 1, false)] {
            let conn = Connection::open(nook.database(&web)).unwrap();
            conn.pragma_update(None, "user_version", version).unwrap();

            let readable = ensure_readable(&nook);

            assert_eq!(readable.is_ok(), is_readable, "{version}: {readable:?}");
            let after: u32 = conn
                .query_row("PRAGMA user_version", [], |row| row.get(0))
                .unwrap();
            assert_eq!(after, version);
        }
    }
}
