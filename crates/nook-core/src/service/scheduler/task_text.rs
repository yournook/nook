//! Finding the long texts of a task, see [`crate::service::task_text`], and its commits.

use super::Scheduler;
use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;
use crate::records::task_log::{self, SETTLED, operations};
use crate::repository::commits::{self, TaskCommit};
use crate::repository::project::{ProjectName, Registry};
use crate::service::task_text::{Stream, TaskText, Text};

impl Scheduler {
    /// Opens `text` of task `id`, which is read only as it is sent.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, task, step, or commit of the task, or if the text
    /// cannot be opened, for example because the logs were deleted.
    pub(crate) async fn read_text(
        &self,
        project: ProjectName,
        id: TaskId,
        text: TaskText,
    ) -> Result<Text, Error> {
        let repository = Registry::load(&self.0.nook)?
            .find_by_name(&project)?
            .git_dir;
        let nook = self.0.nook.clone();
        let name = project.clone();
        self.with_store(&project, move |store| {
            store.task(id)?;
            let logs = nook.task_logs(&name, id);
            match text {
                TaskText::Log {
                    step,
                    stream,
                    from,
                    only_settled,
                } => {
                    let files = task_log::with_id(&logs, &step)
                        .ok_or_else(|| Error::other(format!("no step has the ID {step:?}")))?;
                    let path = match stream {
                        Stream::Stdout => files.stdout,
                        Stream::Stderr => files.stderr,
                    };
                    let limit = if only_settled { SETTLED } else { u64::MAX };
                    Text::of_file(&path, from, limit)
                }
                TaskText::Operations { run, from } => {
                    let path = operations::path(&task_log::run_dir(&logs, run));
                    Text::of_file(&path, from, u64::MAX)
                }
                TaskText::Diff => Text::of_file(&nook.task_diff(&name, id), 0, u64::MAX),
                TaskText::File { path } => {
                    let [base, commit] = ends(store, id)?.ok_or_else(|| no_commit(id))?;
                    let patch = commits::file_patch(&repository, &base, &commit, &path)?;
                    Ok(Text::of_patch(patch))
                }
                TaskText::Commit { hash } => {
                    let [base, commit] = ends(store, id)?.ok_or_else(|| no_commit(id))?;
                    let commits = commits::list(&repository, &base, &commit)?;
                    if !commits.iter().any(|commit| commit.hash == hash) {
                        return Err(Error::other(format!("task {id} has no commit {hash:?}")));
                    }
                    let patch = commits::commit_patch(&repository, &base, &hash)?;
                    Ok(Text::of_patch(patch))
                }
            }
        })
        .await
    }

    /// The commits of task `id`, the oldest first, or none if it has no commit to check.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or task, and as [`commits::list`] does.
    pub(crate) async fn commits(
        &self,
        project: &ProjectName,
        id: TaskId,
    ) -> Result<Vec<TaskCommit>, Error> {
        let repository = Registry::load(&self.0.nook)?.find_by_name(project)?.git_dir;
        self.with_store(project, move |store| match ends(store, id)? {
            Some([base, commit]) => commits::list(&repository, &base, &commit),
            None => Ok(Vec::new()),
        })
        .await
    }

    /// How many operations the list of the agent of `run` has, and whether there were more
    /// than fit.
    ///
    /// # Errors
    ///
    /// Fails if there is no such list.
    pub(crate) async fn count_operations(
        &self,
        project: &ProjectName,
        id: TaskId,
        run: u32,
    ) -> Result<(usize, bool), Error> {
        let logs = self.0.nook.task_logs(project, id);
        let path = operations::path(&task_log::run_dir(&logs, run));
        self.blocking(move |_| {
            operations::count(&path).map_err(|source| {
                Error::failed(format!("could not read {}", path.display()), source)
            })
        })
        .await
    }
}

/// The commit that the changes of task `id` are compared with, and the one with the changes, if
/// it has them.
fn ends(store: &EventStore, id: TaskId) -> Result<Option<[String; 2]>, Error> {
    store.task(id)?;
    let found = store.history(id)?.found;
    Ok(found
        .diff
        .zip(found.commit)
        .map(|(diff, commit)| [diff.base_commit, commit]))
}

fn no_commit(id: TaskId) -> Error {
    Error::other(format!("task {id} has no commit to show"))
}

#[cfg(test)]
mod tests;
