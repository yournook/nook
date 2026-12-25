//! Finding the long texts of a task, see [`crate::task_text`], and its commits.

use super::Scheduler;
use crate::Error;
use crate::commits::{self, TaskCommit};
use crate::operation;
use crate::project::{ProjectName, Registry};
use crate::store::EventStore;
use crate::task::TaskId;
use crate::task_log::{self, SETTLED};
use crate::task_text::{Stream, TaskText, Text};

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
                    let path = operation::log::path(&task_log::run_dir(&logs, run));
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
        let path = operation::log::path(&task_log::run_dir(&logs, run));
        self.blocking(move |_| {
            operation::log::count(&path).map_err(|source| {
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
mod tests {
    use std::fs;

    use crate::event::{CommitRecorded, DiffSummary};
    use crate::operation;
    use crate::protocol::Response;
    use crate::scheduler::fixture::{App, DO_NOTHING};
    use crate::store::fixture::created;
    use crate::task::TaskId;
    use crate::task_log;
    use crate::task_text::{Stream, TaskText};

    /// A project with two tasks that are only recorded.
    struct Fixture {
        app: App,
        id: TaskId,
    }

    impl Fixture {
        fn new() -> Self {
            let app = App::new(DO_NOTHING);
            let mut store = app.open_store();
            let id = store.create_task(|_| created("nook/1")).unwrap().id;
            store.create_task(|_| created("nook/2")).unwrap();
            Self { app, id }
        }

        /// Records that the task made the commits from `base` to `commit`.
        fn record(&self, base: &str, commit: &str) {
            let mut store = self.app.open_store();
            let recorded = CommitRecorded {
                commit: commit.to_owned(),
                created: false,
            };
            store.record_commit(self.id, recorded).unwrap();
            let summary = DiffSummary {
                base_commit: base.to_owned(),
                files: Vec::new(),
            };
            store.record_diff_summary(self.id, summary).unwrap();
        }

        /// The whole text, or why there is none.
        async fn read(&self, text: TaskText) -> Result<String, String> {
            let App {
                scheduler, project, ..
            } = &self.app;
            let text = scheduler.read_text(project.clone(), self.id, text).await;
            let mut text = text.map_err(|error| error.to_string())?;
            let mut all = Vec::new();
            loop {
                match text.next() {
                    (Response::TaskText(piece), is_last) => {
                        all.extend(piece.bytes);
                        if is_last {
                            return Ok(String::from_utf8(all).unwrap());
                        }
                    }
                    (Response::Error { message, .. }, true) => return Err(message),
                    other => panic!("this is no piece of a text: {other:?}"),
                }
            }
        }
    }

    fn log(step: &str, stream: Stream, from: u64) -> TaskText {
        TaskText::Log {
            step: step.to_owned(),
            stream,
            from,
            only_settled: false,
        }
    }

    #[tokio::test]
    async fn each_text_of_a_task_is_the_file_that_the_daemon_wrote_for_it() {
        let fixture = Fixture::new();
        let App { nook, project, .. } = &fixture.app;
        let logs = nook.task_logs(project, fixture.id);
        let second = task_log::run_dir(&logs, 2);
        fs::create_dir_all(&second).unwrap();
        fs::write(logs.join("agent.stdout"), "said").unwrap();
        fs::write(logs.join("agent.stderr"), "warned").unwrap();
        fs::write(second.join("agent.stdout"), "said again").unwrap();
        fs::write(operation::log::path(&second), "a line").unwrap();
        // The checks that a restarted daemon runs again have a directory of their own.
        fs::create_dir(second.join("pass-2")).unwrap();
        fs::write(second.join("check-1.stdout"), "interrupted").unwrap();
        fs::write(second.join("pass-2/check-1.stdout"), "passed").unwrap();
        let diff = nook.task_diff(project, fixture.id);
        fs::create_dir_all(diff.parent().unwrap()).unwrap();
        fs::write(diff, "a diff").unwrap();

        for (text, expected) in [
            (log("agent", Stream::Stdout, 0), "said"),
            (log("agent", Stream::Stderr, 2), "rned"),
            (log("run-2/agent", Stream::Stdout, 5), "again"),
            (log("run-2/pass-2/check-1", Stream::Stdout, 0), "passed"),
            (TaskText::Operations { run: 2, from: 2 }, "line"),
            (TaskText::Diff, "a diff"),
        ] {
            let read = fixture.read(text.clone()).await;
            assert_eq!(read.as_deref(), Ok(expected), "{text:?}");
        }
    }

    #[tokio::test]
    async fn what_does_not_belong_to_the_task_is_refused() {
        let fixture = Fixture::new();
        let App { repo, .. } = &fixture.app;
        let file = |path: &str| TaskText::File {
            path: path.to_owned(),
        };
        let commit = |hash: &str| TaskText::Commit {
            hash: hash.to_owned(),
        };
        let before = repo.head();
        let refused = [
            (log("../2/agent", Stream::Stdout, 0), "no step has the ID"),
            (file("a.txt"), "has no commit to show"),
            (commit(&before), "has no commit to show"),
        ];
        for (text, reason) in refused {
            let error = fixture.read(text).await.unwrap_err();
            assert!(error.contains(reason), "{error}");
        }

        repo.write("a.txt", "one\n");
        let first = repo.commit("first");
        repo.write("b.txt", "two\n");
        let last = repo.commit("last");
        repo.write("a.txt", "of somebody else\n");
        let later = repo.commit("later");
        fixture.record(&before, &last);

        for other in [&*before, &*later, "HEAD", "--output=x", &first[..10]] {
            let error = fixture.read(commit(other)).await.unwrap_err();
            assert!(error.contains("has no commit \""), "{error}");
        }
        let patch = fixture.read(commit(&first)).await.unwrap();
        assert!(patch.starts_with("1\t0\ta.txt\n\n"), "{patch}");
        let patch = fixture.read(file("a.txt")).await.unwrap();
        assert!(patch.ends_with("\n+one\n"), "{patch}");
        // A file that the task did not change has no patch, wherever it is.
        for other in ["nook.toml", "../../nook.db", "/etc/passwd"] {
            let read = fixture.read(file(other)).await;
            assert!(!read.is_ok_and(|text| !text.is_empty()), "{other}");
        }
    }

    #[tokio::test]
    async fn the_commits_are_those_that_were_recorded() {
        let fixture = Fixture::new();
        let App {
            scheduler,
            project,
            repo,
            ..
        } = &fixture.app;
        let messages = async || -> Vec<String> {
            let commits = scheduler.commits(project, fixture.id).await.unwrap();
            commits.into_iter().map(|commit| commit.message).collect()
        };
        assert_eq!(messages().await, [""; 0]);

        let base = repo.head();
        repo.write("a.txt", "one\n").commit("first");
        repo.write("a.txt", "two\n");
        fixture.record(&base, &repo.commit("second"));

        assert_eq!(messages().await, ["first", "second"]);
    }

    #[tokio::test]
    async fn a_task_that_does_not_exist_has_no_text() {
        let fixture = Fixture::new();
        let unknown = Fixture {
            id: TaskId::new(9).unwrap(),
            ..fixture
        };

        let error = unknown.read(TaskText::Diff).await.unwrap_err();

        assert_eq!(error, "no task 9");
    }
}
