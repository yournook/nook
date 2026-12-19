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
//! The commit has the author that git is configured with for the repository.
//! No hook runs and the commit is not signed: a hook could change or refuse the
//! commit, and a signing program could wait for a passphrase that nobody types.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use tokio::task::spawn_blocking;

use crate::Error;
use crate::config;
use crate::error::describe;
use crate::event::{CommitRecorded, DiffSummary, FileChange, StateChanged};
use crate::git::{git, git_line, run_git, untracked_path};
use crate::prepared;
use crate::store::EventStore;
use crate::task::{Task, TaskState};
use crate::transition::Trigger;

/// How many changed files an error names.
const MAX_LISTED: usize = 10;

/// Commits the changes left in the worktree of `task`, if there are any, and
/// records the commit to verify and its diff summary against `base_commit`.
///
/// `base_commit` is the commit that [`worktree::create`](crate::worktree::create)
/// returned, and `config` the configuration the worktree was prepared with.
///
/// If a step fails, the task, which must be Verifying, moves to Error with the
/// failure as the reason, and the failure is returned. On success the state
/// does not change.
///
/// # Errors
///
/// Returns [`Error::NotOnTaskBranch`] if the agent left another branch or no
/// branch checked out, [`Error::Git`] if git cannot be run or a git command
/// fails, and the errors of recording in the store.
///
/// # Panics
///
/// Panics if committing panics.
pub async fn run(
    store: &mut EventStore,
    task: &Task,
    base_commit: &str,
    config: &config::Worktree,
) -> Result<CommitRecorded, Error> {
    let result = commit_and_record(store, task, base_commit, config).await;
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
) -> Result<CommitRecorded, Error> {
    let (recorded, summary) = {
        let (task, base_commit) = (task.clone(), base_commit.to_owned());
        let prepared = config.copy.iter().chain(&config.shared).cloned().collect();
        spawn_blocking(move || {
            let recorded = commit(&task, prepared)?;
            let summary = diff_summary(&task, base_commit, &recorded.commit)?;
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
    store.record_diff_summary(task.id, summary)?;
    Ok(recorded)
}

/// Commits what is left in the worktree except the `prepared` paths.
fn commit(task: &Task, prepared: Vec<PathBuf>) -> Result<CommitRecorded, Error> {
    let worktree = &task.worktree;
    let head = git_line(worktree, &["symbolic-ref", "--quiet", "HEAD"])?;
    if head.as_deref() != Some(&format!("refs/heads/{}", task.branch)) {
        return Err(Error::NotOnTaskBranch {
            branch: task.branch.clone(),
            head,
        });
    }

    run_git(worktree, &["add", "--all"])?;
    // Taken out afterwards rather than excluded with a pathspec, because
    // `git add` fails if a pathspec, even an excluding one, names an ignored
    // file. This also covers a path that the agent has staged.
    for path in prepared {
        let path = path
            .to_str()
            .ok_or(Error::NonUtf8Path { path: path.clone() })?;
        let tracked = run_git(worktree, &["ls-tree", "HEAD", "--", path])?;
        if tracked.is_empty() {
            run_git(
                worktree,
                &[
                    "--literal-pathspecs",
                    "rm",
                    "--cached",
                    "-r",
                    "--force",
                    "--quiet",
                    "--ignore-unmatch",
                    "--",
                    path,
                ],
            )?;
        }
    }

    let created = git(worktree, &["diff-index", "--cached", "--quiet", "HEAD"])?.is_none();
    if created {
        run_git(
            worktree,
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "--message",
                &format!("nook: commit the changes of task {}", task.id),
            ],
        )?;
    }
    let commit = run_git(worktree, &["rev-parse", "HEAD"])?.trim().to_owned();
    Ok(CommitRecorded { commit, created })
}

/// Fails if `worktree` holds something else than `commit`: another commit is
/// checked out, or a file differs from it or is not in it. Ignored files do not
/// count, and neither does what is untracked at or below the paths that `config`
/// prepares, because [`run`] leaves it out of the commit.
pub(crate) fn ensure_matches(
    worktree: &Path,
    commit: &str,
    config: &config::Worktree,
) -> Result<(), Error> {
    let mismatch = |changes: String| Error::WorktreeChanged {
        commit: commit.to_owned(),
        changes,
    };
    let head = run_git(worktree, &["rev-parse", "HEAD"])?;
    if head.trim() != commit {
        return Err(mismatch(format!("HEAD is {}", head.trim())));
    }
    let status = run_git(
        worktree,
        &[
            "status",
            "--porcelain",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=none",
            "--no-renames",
        ],
    )?;
    let prepared: Vec<PathBuf> = prepared::paths(config).collect();
    let changes: Vec<String> = status
        .split_terminator('\0')
        .filter(|record| {
            !untracked_path(record)
                .is_some_and(|path| prepared.iter().any(|entry| path.starts_with(entry)))
        })
        // A path may contain control characters, even a newline.
        .map(|record| record.replace(char::is_control, "?"))
        .collect();
    if changes.is_empty() {
        return Ok(());
    }
    let mut listed = changes[..changes.len().min(MAX_LISTED)].join("\n");
    if changes.len() > MAX_LISTED {
        let _ = write!(listed, "\nand {} more", changes.len() - MAX_LISTED);
    }
    Err(mismatch(listed))
}

/// What changed between `base_commit` and `commit`. A renamed file counts as a
/// deleted and an added one.
fn diff_summary(task: &Task, base_commit: String, commit: &str) -> Result<DiffSummary, Error> {
    let output = run_git(
        &task.worktree,
        &[
            "diff-tree",
            "-r",
            "-z",
            "--numstat",
            "--no-renames",
            &base_commit,
            commit,
        ],
    )?;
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
