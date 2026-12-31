//! What Nook wrote to the issue of each task, so that it finds its comment again. It is no
//! event: it says nothing about the task, and only the last text counts.

use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{OptionalExtension as _, params};

use super::task_id;
use super::{EventStore, InDatabase as _};
use crate::Error;
use crate::records::issue::report::IssueReport;
use crate::records::task::TaskId;

impl EventStore {
    /// Keeps `report` as what was written to the issue of the task `id`.
    pub(crate) fn save_issue_report(
        &mut self,
        id: TaskId,
        report: &IssueReport,
    ) -> Result<(), Error> {
        let data = serde_json::to_string(report).expect("it has only texts for keys");
        let sql = "INSERT OR REPLACE INTO issue_reports (task_id, data) VALUES (?1, ?2)";
        let saved = self.conn.execute(sql, params![id.get(), data]);
        saved.map(drop).in_db(&self.path)
    }

    /// What was written to the issue of the task `id`, or `None` if Nook never tried.
    pub(crate) fn issue_report(&self, id: TaskId) -> Result<Option<IssueReport>, Error> {
        let sql = "SELECT data FROM issue_reports WHERE task_id = ?1";
        let row = self
            .conn
            .query_row(sql, [id.get()], |row| row.get::<_, String>(0));
        let data = row.optional().in_db(&self.path)?;
        data.map(|data| decode(&data, &self.path)).transpose()
    }

    /// What was written to the issue of each task for which Nook tried.
    pub(crate) fn issue_reports(&self) -> Result<BTreeMap<TaskId, IssueReport>, Error> {
        let mut statement = self
            .conn
            .prepare("SELECT task_id, data FROM issue_reports")
            .in_db(&self.path)?;
        let rows = statement
            .query_map([], |row| Ok((task_id(row, 0)?, row.get::<_, String>(1)?)))
            .in_db(&self.path)?;
        rows.map(|row| {
            let (id, data) = row.in_db(&self.path)?;
            Ok((id, decode(&data, &self.path)?))
        })
        .collect()
    }
}

fn decode(data: &str, path: &Path) -> Result<IssueReport, Error> {
    serde_json::from_str(data).map_err(|source| {
        let what = format!(
            "what was written to an issue is not valid in {}",
            path.display()
        );
        Error::failed(what, source)
    })
}

#[cfg(test)]
mod tests;
