//! What Nook read about the issues of a project. Unlike the events, it is replaced when
//! GitHub says something new, because GitHub keeps the history of an issue. The texts that a
//! person agreed to are here too, and stay when what was read is forgotten.

use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{OptionalExtension as _, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::{EventStore, InDatabase as _, begin};
use crate::Error;
use crate::records::issue::Issue;
use crate::records::issue::known::{IssueSync, KnownIssue};

impl EventStore {
    /// How far the issues are read, or `None` if Nook does not read them.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if SQLite fails.
    pub fn issue_sync(&self) -> Result<Option<IssueSync>, Error> {
        let row = self
            .conn
            .query_row("SELECT data FROM issue_sync", [], |row| {
                row.get::<_, String>(0)
            });
        let data = row.optional().in_db(&self.path)?;
        data.map(|data| decode(&data, &self.path)).transpose()
    }

    /// Every issue that Nook has read, ordered by number.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if SQLite fails.
    pub fn issues(&self) -> Result<Vec<KnownIssue>, Error> {
        let mut statement = self
            .conn
            .prepare("SELECT data FROM issues ORDER BY number")
            .in_db(&self.path)?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .in_db(&self.path)?;
        rows.map(|data| decode(&data.in_db(&self.path)?, &self.path))
            .collect()
    }

    /// Replaces how far the issues are read and those that `changed`, at once.
    pub(crate) fn save_issues<'a>(
        &mut self,
        sync: &IssueSync,
        changed: impl IntoIterator<Item = &'a KnownIssue>,
    ) -> Result<(), Error> {
        let path = &self.path;
        let tx = begin(&mut self.conn).in_db(path)?;
        tx.execute(
            "INSERT OR REPLACE INTO issue_sync (id, data) VALUES (1, ?1)",
            [encode(sync)],
        )
        .in_db(path)?;
        for issue in changed {
            tx.execute(
                "INSERT OR REPLACE INTO issues (number, data) VALUES (?1, ?2)",
                params![issue.number, encode(issue)],
            )
            .in_db(path)?;
        }
        tx.commit().in_db(path)?;
        self.recorded.send_replace(());
        Ok(())
    }

    /// The issues whose text a person has agreed to, as they read them, by their numbers.
    pub(crate) fn agreed_issues(&self) -> Result<BTreeMap<u64, Issue>, Error> {
        let mut statement = self
            .conn
            .prepare("SELECT data FROM agreed_issues")
            .in_db(&self.path)?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .in_db(&self.path)?;
        rows.map(|data| {
            let issue: Issue = decode(&data.in_db(&self.path)?, &self.path)?;
            Ok((issue.number, issue))
        })
        .collect()
    }

    /// Keeps `issue` as the one that a person agreed to, in place of an earlier text of it.
    pub(crate) fn agree_to_issue(&mut self, issue: &Issue) -> Result<(), Error> {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO agreed_issues (number, data) VALUES (?1, ?2)",
                params![issue.number, encode(issue)],
            )
            .in_db(&self.path)?;
        Ok(())
    }

    /// Forgets everything that was read about the issues.
    pub(crate) fn forget_issues(&mut self) -> Result<(), Error> {
        self.conn
            .execute_batch("BEGIN IMMEDIATE; DELETE FROM issues; DELETE FROM issue_sync; COMMIT;")
            .in_db(&self.path)?;
        self.recorded.send_replace(());
        Ok(())
    }
}

fn encode(value: &impl Serialize) -> String {
    serde_json::to_string(value).expect("it has only texts for keys")
}

fn decode<T: DeserializeOwned>(data: &str, path: &Path) -> Result<T, Error> {
    serde_json::from_str(data).map_err(|source| {
        let what = format!("an issue in {} is not valid", path.display());
        Error::failed(what, source)
    })
}
