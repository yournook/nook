//! What Nook wrote to the issues of each task, so that it finds its comments again. It is no
//! event: it says nothing about the task, and only the last text counts.

use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension as _, params};
use serde::{Deserialize, Serialize};

use super::{EventStore, InDatabase as _, begin};
use crate::Error;
use crate::issue::report::IssueReport;
use crate::task::TaskId;

/// What the table has for a task. A task that never had another issue has one report, which looks
/// as it did when there could be no other.
#[derive(Serialize, Deserialize)]
struct Row {
    #[serde(flatten)]
    newest: IssueReport,
    /// Those of the issues that it had before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    earlier: Vec<IssueReport>,
}

impl EventStore {
    /// Keeps `report` as what was written to its issue for the task `id`. What was written to
    /// another issue of the task stays.
    pub(crate) fn save_issue_report(
        &mut self,
        id: TaskId,
        report: &IssueReport,
    ) -> Result<(), Error> {
        let path = &self.path;
        let tx = begin(&mut self.conn).in_db(path)?;
        let mut newest = report.clone();
        let mut earlier = read(&tx, path, id)?;
        if let Some(known) = earlier.iter().position(|known| known.is_same(report)) {
            earlier[known] = newest;
            newest = earlier.remove(0);
        }
        let row = Row { newest, earlier };
        let data = serde_json::to_string(&row).expect("it has only texts for keys");
        let sql = "INSERT OR REPLACE INTO issue_reports (task_id, data) VALUES (?1, ?2)";
        tx.execute(sql, params![id, data]).in_db(path)?;
        tx.commit().in_db(path)
    }

    /// What was written for the task `id` to its issue `number`, or `None` if Nook never tried.
    pub(crate) fn issue_report(
        &self,
        id: TaskId,
        number: u64,
    ) -> Result<Option<IssueReport>, Error> {
        let mut reports = self.issue_reports_of(id)?.into_iter();
        Ok(reports.find(|report| report.is_about(Some(number))))
    }

    /// What was written to each issue that the task `id` has or had. That of the newest is first.
    pub(crate) fn issue_reports_of(&self, id: TaskId) -> Result<Vec<IssueReport>, Error> {
        read(&self.conn, &self.path, id)
    }

    /// The same for each task for which Nook tried to write something.
    pub(crate) fn issue_reports(&self) -> Result<BTreeMap<TaskId, Vec<IssueReport>>, Error> {
        let mut statement = self
            .conn
            .prepare("SELECT task_id, data FROM issue_reports")
            .in_db(&self.path)?;
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))
            .in_db(&self.path)?;
        rows.map(|row| {
            let (id, data) = row.in_db(&self.path)?;
            Ok((id, decode(&data, &self.path)?))
        })
        .collect()
    }
}

fn read(conn: &Connection, path: &Path, id: TaskId) -> Result<Vec<IssueReport>, Error> {
    let sql = "SELECT data FROM issue_reports WHERE task_id = ?1";
    let row = conn.query_row(sql, [id], |row| row.get::<_, String>(0));
    let data = row.optional().in_db(path)?;
    data.map_or(Ok(Vec::new()), |data| decode(&data, path))
}

fn decode(data: &str, path: &Path) -> Result<Vec<IssueReport>, Error> {
    let row: Row = serde_json::from_str(data).map_err(|source| {
        let what = format!(
            "what was written to an issue is not valid in {}",
            path.display()
        );
        Error::failed(what, source)
    })?;
    Ok([vec![row.newest], row.earlier].concat())
}

#[cfg(test)]
mod tests {
    use crate::issue::report::{IssuePlace, IssueReport};
    use crate::store::fixture::{Fixture, created};
    use crate::task::TaskId;

    fn report(id: TaskId, number: u64) -> IssueReport {
        let repository = "yournook/app".to_owned();
        IssueReport::new(id, IssuePlace { repository, number })
    }

    #[test]
    fn what_was_written_last_for_each_task_is_kept_and_is_no_event() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let [one, other] =
            ["nook/1", "nook/2"].map(|branch| store.create_task(|_| created(branch)).unwrap().id);
        assert_eq!(store.issue_report(one, 7).unwrap(), None);
        let last = store.last_seq().unwrap();
        let (old, of_other) = (report(one, 7), report(other, 7));
        let mut new = old.clone();
        new.problem = Some("No".to_owned());

        store.save_issue_report(one, &old).unwrap();
        store.save_issue_report(one, &new).unwrap();
        store.save_issue_report(other, &of_other).unwrap();

        assert_eq!(store.last_seq().unwrap(), last);
        let store = fixture.open();
        assert_eq!(store.issue_report(one, 7).unwrap(), Some(new.clone()));
        let all = [(one, vec![new]), (other, vec![of_other])].into();
        assert_eq!(store.issue_reports().unwrap(), all);
    }

    #[test]
    fn what_was_written_to_each_issue_of_a_task_is_kept_on_its_own() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        let [first, mut second, mut third] = [7, 8, 9].map(|number| report(id, number));
        for report in [&first, &second, &third] {
            store.save_issue_report(id, report).unwrap();
        }
        for (changed, problem) in [(&mut second, "No"), (&mut third, "Not either")] {
            changed.problem = Some(problem.to_owned());
            store.save_issue_report(id, changed).unwrap();
        }

        let store = fixture.open();
        let mut all = store.issue_reports_of(id).unwrap();
        assert_eq!(all[0], third);
        all.sort_by_key(|report| report.issue.as_ref().map(|issue| issue.number));
        assert_eq!(all, [first, second.clone(), third]);
        assert_eq!(store.issue_report(id, 8).unwrap(), Some(second));
        assert_eq!(store.issue_report(id, 10).unwrap(), None);
    }

    #[test]
    fn a_report_of_an_earlier_version_is_about_the_only_issue_of_its_task() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        let data = r#"{"marker":"<!-- nook task 1 5 -->","renamed":null,
            "comment":{"id":3,"text":"passed"},"labels":{"running":true},"is_gone":false,
            "problem":"No"}"#;
        let sql = "INSERT INTO issue_reports (task_id, data) VALUES (?1, ?2)";
        store.conn().execute(sql, (id, data)).unwrap();

        let mut report = store.issue_report(id, 7).unwrap().unwrap();
        assert_eq!(report.describe_problem(Some(7)).as_deref(), Some("No"));
        report.problem = None;
        store.save_issue_report(id, &report).unwrap();
        assert_eq!(store.issue_reports_of(id).unwrap(), [report]);
    }
}
