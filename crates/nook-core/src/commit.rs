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
//! directories. What the setup made and nobody has changed since is left out too, see
//! `prepared/made.rs`.
//!
//! The subject of the commit is the title of the task, because people read it in the
//! history of the base branch. The number of the task is in a trailer.
//!
//! The commit has the author that git is configured with for the repository.
//! No hook file runs and the commit is not signed: a hook could change or refuse the
//! commit, and a signing program could wait for a passphrase that nobody types. Git has
//! no option against a hook that is a command in the configuration (`hook.<name>.command`).

pub(crate) mod event;
mod unsolved;

use std::collections::{BTreeMap, HashSet};
use std::io::{self, Write as _};
use std::path::Path;
use std::sync::Arc;

use tokio::task::spawn_blocking;

pub(crate) use self::unsolved::undecided;
use self::unsolved::unsolved;
use crate::Error;
use crate::by_hand;
use crate::config;
use crate::earlier::event::UpdateConflict;
use crate::earlier::taken::taken_since;
use crate::error::describe;
use crate::event::{BuiltOn, CommitRecorded, CommitsFound, DiffSummary, FileChange, StateChanged};
use crate::prepared::made::LeftOut;
use crate::private;
use crate::retry_stop::with_daemon::settle;
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::history::History;
use crate::task::{Task, TaskId, TaskState};
use crate::task_git::TaskGit;
use crate::task_git::sparse::staged::Expected;
use crate::transition::Trigger;

/// Without it, Git leaves out a submodule that has `ignore = all` in `.gitmodules`, which
/// the agent can write.
pub(crate) const ALL_SUBMODULES: &str = "--ignore-submodules=none";

/// Commits the changes left in the worktree of `task`, if there are any, and
/// records and returns the commit to verify and its diff summary. The whole diff
/// goes to the file `diff`, which only its owner can read. The file is empty if
/// nothing changed. If the run takes over commits, or if Nook has just merged the base branch, the
/// worktree must hold exactly that, and nothing is committed.
///
/// `base_commit` is the commit that [`worktree::create`](crate::worktree::create)
/// returned. The changes are counted against it, or against the newest commit of
/// the base branch that the task has merged since, see `bases.rs`. `config` is
/// the configuration the worktree was prepared with, and `git` the one that was
/// opened before the agent started.
///
/// If a step fails, the task, which must be Verifying, moves to Error with the
/// failure as the reason, and the failure is returned. After an automatic retry, that waits until it
/// is known whether `supervisor` shuts down too, or until `cancel` completes. On success the state
/// does not change.
///
/// # Errors
///
/// Fails if the agent left another branch or no branch checked out or a new repository in
/// the worktree, if git cannot be run or a git command fails, if the diff cannot be
/// written, and if the store cannot record it.
pub async fn run(
    (supervisor, cancel): (&Supervisor, impl Future<Output = ()>),
    store: &mut EventStore,
    task: &Task,
    base_commit: &str,
    config: &config::Worktree,
    git: &Arc<TaskGit>,
    diff: &Path,
) -> Result<(CommitRecorded, DiffSummary), Error> {
    let result = commit_and_record(store, task, base_commit, config, git, diff).await;
    if let Err(error) = &result {
        let history = store.history(task.id)?;
        let step = match history
            .update
            .as_ref()
            .and_then(|update| update.base.as_ref())
        {
            Some(base) => &format!("check the merge with {base}"),
            None if history.taken.is_some() => "take over the commits",
            None => "commit the changes",
        };
        let change = StateChanged::new(
            TaskState::Verifying,
            Trigger::CommitFailed,
            format!("could not {step}: {}", describe(error)),
        )?;
        settle(supervisor, store, task.id, &change, cancel).await;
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
    let comparison = Comparison::read(store, task.id, base_commit, config)?;
    let (comparison, open, undecided) = {
        let (git, task) = (git.clone(), task.clone());
        spawn_blocking(move || {
            // Before anything else, because another branch can be one without a commit.
            git.ensure_on_branch(&task.branch)?;
            let (left_out, history) = (&comparison.left_out, &comparison.history);
            let (open, undecided) = undecided(&git, &task, history, left_out)?;
            Ok::<_, Error>((comparison, open, undecided))
        })
        .await
        .expect("looking for a conflict does not panic")?
    };
    if let Some(undecided) = undecided {
        store.record(task.id, undecided)?;
    }
    let (recorded, summary, taken, found) = {
        let (git, task, diff) = (git.clone(), task.clone(), diff.to_path_buf());
        spawn_blocking(move || {
            let (taken, base_commit) = comparison.start(&git)?;
            let left_out = &comparison.left_out;
            let recorded = if let Some(taken) = &comparison.history.taken {
                by_hand::ensure_all_committed(&git, &task.branch, &taken.commit, left_out)?;
                git.refuse_new_repositories(&base_commit)?;
                CommitRecorded {
                    commit: taken.commit.clone(),
                    created: false,
                }
            } else if let Some(update) = &comparison.history.update
                && update.base.is_some()
            {
                // Whatever else is there is from somebody who did not ask for a commit.
                git.ensure_matches(&update.merged, left_out)
                    .map_err(|error| {
                        error.reworded(format!(
                            "{}\nif files are named here, commit or undo what changed in them; then \
                             let the gates run again",
                            describe(&error)
                        ))
                    })?;
                CommitRecorded {
                    commit: update.merged.clone(),
                    created: false,
                }
            } else {
                commit(&git, &task, &base_commit, left_out, &comparison.history)?
            };
            write_diff(&git, &base_commit, &recorded.commit, &diff)?;
            let summary = diff_summary(&git, base_commit, &recorded.commit)?;
            let history = &comparison.history;
            let found = CommitsFound {
                by_hand: None,
                kept: by_hand::kept(git.common_dir(), history, &[&recorded.commit])?,
                without_base: false,
            };
            let found = Some(found).filter(|found| !found.is_known(history));
            // One that is merged already is not taken again, and only this says that it is solved.
            let is_merged = { task.base_conflict() }.is_some_and(UpdateConflict::is_merged);
            let same = is_merged.then(|| task.built_on(&comparison.base_commit));
            let taken = match taken.or(same) {
                Some(taken) => {
                    let (repo, commit) = (git.common_dir(), &recorded.commit);
                    let left = { open.as_ref() }
                        .map(|open| unsolved(repo, history, commit, open))
                        .transpose()?;
                    Some((taken, left.flatten()))
                }
                None => None,
            };
            Ok::<_, Error>((recorded, summary, taken, found))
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
    store.record_result(task.id, taken, (&recorded, found), &summary)?;
    Ok((recorded, summary))
}

/// What says with which commit the changes of a task are compared, as it is recorded now.
pub(crate) struct Comparison {
    task: Task,
    /// The commit of every task. The earlier ones can have changed since the run began.
    commits: BTreeMap<TaskId, Option<String>>,
    history: History,
    base_commit: String,
    /// What is no part of the changes.
    pub(crate) left_out: LeftOut,
}

impl Comparison {
    /// Reads it for the task `id`. `base_commit` and `config` are as for [`run`].
    pub(crate) fn read(
        store: &EventStore,
        id: TaskId,
        base_commit: &str,
        config: &config::Worktree,
    ) -> Result<Self, Error> {
        let history = store.history(id)?;
        let commits = store.tasks()?.into_iter().map(|it| (it.id, it.commit));
        Ok(Self {
            task: store.task(id)?,
            commits: commits.collect(),
            left_out: LeftOut::new(config, history.placed.as_ref()),
            history,
            base_commit: base_commit.to_owned(),
        })
    }

    /// What the index of the worktree can have because of Nook.
    pub(crate) fn expected(&self) -> Expected {
        self.history.expected()
    }

    /// The commit to compare the worktree of `git` with, and before it what the branch is built
    /// on by now, if that is not recorded yet.
    pub(crate) fn start(&self, git: &TaskGit) -> Result<(Option<BuiltOn>, String), Error> {
        let (history, base_commit) = (&self.history, &self.base_commit);
        let taken = taken_since(git, &self.task, &self.commits, history, base_commit)?;
        let mut bases = history.bases.clone();
        bases.add(taken.as_ref().and_then(|taken| taken.from_github.clone()));
        let start = taken.as_ref().map_or(base_commit, |taken| &taken.start);
        let start = bases.merged(git, start)?;
        Ok((taken, start))
    }
}

/// Writes what changed between `base_commit` and `now`, a commit or a tree, to the file `diff`,
/// which only its owner can read.
pub(crate) fn write_diff(
    git: &TaskGit,
    base_commit: &str,
    now: &str,
    diff: &Path,
) -> Result<(), Error> {
    let patch = git.diff(base_commit, now)?;
    write_private(diff, &patch).map_err(|source| {
        Error::failed(
            format!("could not write the diff {}", diff.display()),
            source,
        )
    })
}

/// Commits what is left in the worktree after the last run of `task`, except what is `left_out`.
/// `history` is that of the task.
pub(crate) fn commit(
    git: &TaskGit,
    task: &Task,
    base_commit: &str,
    left_out: &LeftOut,
    history: &History,
) -> Result<CommitRecorded, Error> {
    git.ensure_on_branch(&task.branch)?;
    let expected = history.expected();
    git.read_to_replace(&expected)?;
    git.add_changes(left_out)?;
    git.refuse_new_repositories(base_commit)?;

    let unchanged = ["diff-index", "--cached", "--quiet", ALL_SUBMODULES, "HEAD"];
    // Without a commit, the next one would take the merge in, whatever that one is about.
    let merges = git.is_merging_as(&expected)?;
    let created = merges || !git.git(unchanged).succeeds()?;
    if created {
        git.git([
            "commit",
            "--quiet",
            "--no-gpg-sign",
            // With "strip" in the settings, a title such as "#52: ..." would be a comment.
            "--cleanup=whitespace",
            "--message",
            &message(task, merges && history.solves()),
        ])
        .run()?;
    }
    git.publish_index()?;
    let commit = git.head()?;
    Ok(CommitRecorded { commit, created })
}

/// The message of a commit with what the last run of `task` changed. If it `solves` a conflict before
/// the gates, it is the merge with the base branch.
fn message(task: &Task, solves: bool) -> String {
    let (title, id) = (task.title(), task.id);
    let base = { task.base_conflict() }.and_then(|conflict| conflict.base.as_ref());
    let later = if let Some(base) = base.filter(|_| solves) {
        format!(" (conflict with {base})")
    } else if task.runs > 1 {
        format!(" (run {})", task.runs)
    } else {
        String::new()
    };
    format!("{title}{later}\n\nNook-Task: {id}")
}

/// What changed between `base_commit` and `commit`. A renamed file counts as a
/// deleted and an added one.
fn diff_summary(git: &TaskGit, base_commit: String, commit: &str) -> Result<DiffSummary, Error> {
    let output = git.git([
        "diff-tree",
        "-r",
        "-z",
        "--raw",
        "--numstat",
        "--no-renames",
        ALL_SUBMODULES,
        &base_commit,
        commit,
    ]);
    let files = parse_changes(&output.entries()?)
        .ok_or_else(|| Error::git("diff-tree", "unexpected output"))?;
    Ok(DiffSummary { base_commit, files })
}

/// Parses `:<modes and objects> <status>` and `<path>` of every file, and after them the
/// entries that [`parse_numstat`] reads.
fn parse_changes(entries: &[String]) -> Option<Vec<FileChange>> {
    let mut new = HashSet::new();
    let mut entries = entries.iter().peekable();
    while let Some(raw) = entries.next_if(|entry| entry.starts_with(':')) {
        let path = entries.next()?;
        if raw.ends_with(" A") {
            new.insert(path.as_str());
        }
    }
    entries.map(|entry| parse_numstat(entry, &new)).collect()
}

/// Writes a file that only its owner can access, and its directory if needed.
/// What an earlier run wrote is replaced.
fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    private::create_parent(path)?;
    private::file()
        .write(true)
        .truncate(true)
        .open(path)?
        .write_all(contents)
}

/// Parses `<added>\t<deleted>\t<path>`, where both counts of a binary file
/// are `-`. `new` has the paths of the files that the base does not have.
fn parse_numstat(entry: &str, new: &HashSet<&str>) -> Option<FileChange> {
    let count = |text: &str| match text {
        "-" => Some(None),
        number => number.parse().ok().map(Some),
    };
    let mut fields = entry.splitn(3, '\t');
    let (added, deleted, path) = (fields.next()?, fields.next()?, fields.next()?);
    Some(FileChange {
        path: path.to_owned(),
        is_new: new.contains(path),
        added: count(added)?,
        deleted: count(deleted)?,
    })
}
