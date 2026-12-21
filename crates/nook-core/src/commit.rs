//! Committing what the agent of a task changed.
//!
//! Once the agent has exited, nook commits everything it left uncommitted to
//! the task branch. The head of the branch is then the code state that the
//! checks verify.
//!
//! The files of `worktree.copy` and the links of `worktree.shared` were put in
//! the worktree by nook, so they are left out of the commit unless the
//! branch already tracks them. A copied `.env` can hold secrets, and a link
//! such as `target` is not ignored by the pattern `target/`, which matches only
//! directories.
//!
//! The subject of the commit is the title of the task, because people read it in the
//! history of the base branch. The number of the task is in a trailer.
//!
//! The commit has the author that git is configured with for the repository.
//! No hook file runs and the commit is not signed: a hook could change or refuse the
//! commit, and a signing program could wait for a passphrase that nobody types. Git has
//! no option against a hook that is a command in the configuration (`hook.<name>.command`).

pub(crate) mod event;

use std::fs::{DirBuilder, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::task::spawn_blocking;

use crate::Error;
use crate::bases::Bases;
use crate::config;
use crate::error::describe;
use crate::event::{CommitRecorded, DiffSummary, FileChange, StateChanged, current_run};
use crate::store::EventStore;
use crate::task::{Task, TaskState};
use crate::task_git::TaskGit;
#[cfg(doc)]
use crate::task_git::TaskGitError;
use crate::task_log::TaskLogError;
use crate::transition::Trigger;

/// Without it, Git leaves out a submodule that has `ignore = all` in `.gitmodules`, which
/// the agent can write.
const ALL_SUBMODULES: &str = "--ignore-submodules=none";

/// Commits the changes left in the worktree of `task`, if there are any, and
/// records and returns the commit to verify and its diff summary. The whole diff
/// goes to the file `diff`, which only its owner can read. The file is empty if
/// nothing changed.
///
/// `base_commit` is the commit that [`worktree::create`](crate::worktree::create)
/// returned. The changes are counted against it, or against the newest commit of
/// the base branch that the task has merged since, see `bases.rs`. `config` is
/// the configuration the worktree was prepared with, and `git` the one that was
/// opened before the agent started.
///
/// If a step fails, the task, which must be Verifying, moves to Error with the
/// failure as the reason, and the failure is returned. On success the state
/// does not change.
///
/// # Errors
///
/// Returns [`TaskGitError::NotOnTaskBranch`] if the agent left another branch or no
/// branch checked out, [`TaskGitError::NestedRepository`] if it left a new repository in
/// the worktree, [`Error::Git`] if git cannot be run or a git command
/// fails, [`TaskLogError::WriteTaskDiff`] if the diff cannot be written, and the errors
/// of recording in the store.
///
/// # Panics
///
/// Panics if committing panics.
pub async fn run(
    store: &mut EventStore,
    task: &Task,
    base_commit: &str,
    config: &config::Worktree,
    git: &Arc<TaskGit>,
    diff: &Path,
) -> Result<(CommitRecorded, DiffSummary), Error> {
    let result = commit_and_record(store, task, base_commit, config, git, diff).await;
    if let Err(error) = &result {
        let change = StateChanged::new(
            TaskState::Verifying,
            Trigger::CommitFailed,
            format!("could not commit the changes: {}", describe(error)),
        )?;
        store.change_state(task.id, change)?;
    }
    result
}

async fn commit_and_record(
    store: &mut EventStore,
    task: &Task,
    base_commit: &str,
    config: &config::Worktree,
    git: &Arc<TaskGit>,
    diff: &Path,
) -> Result<(CommitRecorded, DiffSummary), Error> {
    let events = store.events(task.id)?;
    let (bases, run) = (Bases::read(&events), current_run(&events));
    let (recorded, summary) = {
        let (git, task, base_commit) = (git.clone(), task.clone(), base_commit.to_owned());
        let diff = diff.to_path_buf();
        let prepared: Vec<PathBuf> = config.copy.iter().chain(&config.shared).cloned().collect();
        spawn_blocking(move || {
            let base_commit = bases.merged(&git, &base_commit)?;
            let recorded = commit(&git, &task, run, &base_commit, &prepared)?;
            let patch = git.diff(&base_commit, &recorded.commit)?;
            write_private(&diff, &patch)
                .map_err(|source| TaskLogError::WriteTaskDiff { path: diff, source })?;
            let summary = diff_summary(&git, base_commit, &recorded.commit)?;
            Ok::<_, Error>((recorded, summary))
        })
        .await
        .expect("committing does not panic")?
    };
    tracing::info!(
        task = %task.id,
        commit = recorded.commit,
        created = recorded.created,
        files = summary.files.len(),
        "recorded the commit to verify"
    );
    store.record_commit(task.id, recorded.clone())?;
    store.record_diff_summary(task.id, summary.clone())?;
    Ok((recorded, summary))
}

/// Commits what is left in the worktree after the run `run`, except the `prepared` paths.
pub(crate) fn commit(
    git: &TaskGit,
    task: &Task,
    run: u32,
    base_commit: &str,
    prepared: &[PathBuf],
) -> Result<CommitRecorded, Error> {
    git.ensure_on_branch(&task.branch)?;
    git.read("HEAD")?;
    git.run(&["add", "--all"])?;
    git.leave_out(prepared)?;
    git.refuse_new_repositories(base_commit)?;

    let created = git
        .find(&["diff-index", "--cached", "--quiet", ALL_SUBMODULES, "HEAD"])?
        .is_none();
    if created {
        git.run(&[
            "commit",
            "--quiet",
            "--no-gpg-sign",
            // With "strip" in the settings, a title such as "#52: ..." would be a comment.
            "--cleanup=whitespace",
            "--message",
            &message(task, run),
        ])?;
    }
    git.publish_index()?;
    let commit = git.run(&["rev-parse", "HEAD"])?.trim().to_owned();
    Ok(CommitRecorded { commit, created })
}

/// The message of a commit with what the run `run` of `task` changed.
fn message(task: &Task, run: u32) -> String {
    let (title, id) = (task.title(), task.id);
    let later = if run > 1 {
        format!(" (run {run})")
    } else {
        String::new()
    };
    format!("{title}{later}\n\nNook-Task: {id}")
}

/// What changed between `base_commit` and `commit`. A renamed file counts as a
/// deleted and an added one.
fn diff_summary(git: &TaskGit, base_commit: String, commit: &str) -> Result<DiffSummary, Error> {
    let output = git.run(&[
        "diff-tree",
        "-r",
        "-z",
        "--numstat",
        "--no-renames",
        ALL_SUBMODULES,
        &base_commit,
        commit,
    ])?;
    let files = output
        .split_terminator('\0')
        .map(parse_numstat)
        .collect::<Option<_>>()
        .ok_or_else(|| Error::Git {
            command: "diff-tree".to_owned(),
            detail: "unexpected output".to_owned(),
        })?;
    Ok(DiffSummary { base_commit, files })
}

/// Writes a file that only its owner can access, and its directory if needed.
/// What an earlier run wrote is replaced.
fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?
        .write_all(contents)
}

/// Parses `<added>\t<deleted>\t<path>`, where both counts of a binary file
/// are `-`.
fn parse_numstat(entry: &str) -> Option<FileChange> {
    let count = |text: &str| match text {
        "-" => Some(None),
        number => number.parse().ok().map(Some),
    };
    let mut fields = entry.splitn(3, '\t');
    Some(FileChange {
        added: count(fields.next()?)?,
        deleted: count(fields.next()?)?,
        path: fields.next()?.to_owned(),
    })
}
