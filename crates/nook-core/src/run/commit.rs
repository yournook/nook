//! The files of `worktree.copy` and the links of `worktree.shared` are left out of the commit
//! unless the branch already tracks them. A copied `.env` can hold secrets, and a link such as
//! `target` is not ignored by the pattern `target/`, which matches only directories. What the setup
//! made and nobody has changed since is left out too, see `repository/prepared/made.rs`.
//!
//! No hook file runs and the commit is not signed: a hook could change or refuse the commit, and a
//! signing program could wait for a passphrase that nobody types. Git has no option against a hook
//! that is a command in the configuration (`hook.<name>.command`).

use std::collections::{BTreeMap, HashSet};
use std::io::{self, Write as _};
use std::path::Path;
use std::sync::Arc;

use nook_protocol::event::{BuiltOn, CommitRecorded, DiffSummary, FileChange, StateChanged};
use tokio::task::spawn_blocking;

use self::messages::{Most, tells_to_skip_ci};
pub(crate) use self::unsolved::undecided;
use self::unsolved::unsolved;
use crate::Error;
use crate::records::config;
use crate::records::store::EventStore;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId, TaskState};
use crate::records::transition::Trigger;
use crate::repository::prepared::made::LeftOut;
use crate::repository::task_git::TaskGit;
use crate::run::by_hand;
use crate::run::by_hand::files::{self, Difference, Files, FilesAt};
use crate::run::earlier::event::UpdateConflict;
use crate::run::earlier::taken::taken_since;
use crate::system::error::describe;
use crate::system::private;

pub(crate) mod event;
mod line_notes;
mod messages;
mod unsolved;

/// Without it, Git leaves out a submodule that has `ignore = all` in `.gitmodules`, which the agent
/// can write.
pub(crate) const ALL_SUBMODULES: &str = "--ignore-submodules=none";

/// Only the owner can read the file `diff`. If the run takes over commits, or if nook has just
/// merged the base branch, the worktree must hold exactly that, and nothing is committed.
///
/// The changes are counted against `base_commit`, or against the newest commit of the base branch
/// that the task has merged since, see `bases.rs`. `config` is the configuration the worktree was
/// prepared with, and `git` the one that was opened before the agent started.
///
/// With `place`, the task is held back from the merge by Nook if what is committed is not as the
/// agent left it, and the files are kept for the next comparison.
///
/// If a step fails, the task moves to Error, and the failure is returned. On success the state does
/// not change.
pub async fn run(
    store: &mut EventStore,
    task: &Task,
    base_commit: &str,
    config: &config::Worktree,
    git: &Arc<TaskGit>,
    diff: &Path,
    place: Option<&FilesAt<'_>>,
) -> Result<(CommitRecorded, DiffSummary), Error> {
    let result = commit_and_record(store, task, base_commit, config, git, diff, place).await;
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
    place: Option<&FilesAt<'_>>,
) -> Result<(CommitRecorded, DiffSummary), Error> {
    let comparison = Comparison::read(store, task.id, base_commit, config)?;
    let (comparison, open, undecided) = {
        let (git, task) = (git.clone(), task.clone());
        spawn_blocking(move || {
            // First, because another branch can be one without a commit.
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
    let files = files::find(store, task.id, place)?;
    let (recorded, files, summary, taken, found) = {
        let (git, task, diff) = (git.clone(), task.clone(), diff.to_path_buf());
        spawn_blocking(move || {
            let (taken, base_commit) = comparison.start(&git)?;
            let left_out = &comparison.left_out;
            let (recorded, others) = if let Some(taken) = &comparison.history.taken {
                by_hand::ensure_all_committed(&git, &task.branch, &taken.commit, left_out)?;
                git.refuse_new_repositories(&base_commit)?;
                let recorded = CommitRecorded {
                    commit: taken.commit.clone(),
                    created: false,
                };
                (recorded, Difference::default())
            } else if let Some(update) = &comparison.history.update
                && update.base.is_some()
            {
                // Any other change is from somebody who did not ask for a commit.
                git.ensure_matches(&update.merged, left_out)
                    .map_err(|error| {
                        error.reworded(format!(
                            "{}\nif files are named here, commit or undo what changed in them; then \
                             let the gates run again",
                            describe(&error)
                        ))
                    })?;
                let recorded = CommitRecorded {
                    commit: update.merged.clone(),
                    created: false,
                };
                (recorded, Difference::default())
            } else {
                let (history, files) = (&comparison.history, files.as_ref());
                commit(&git, &task, &base_commit, left_out, history, files)?
            };
            let files = files.map(|files| {
                let others = files.follow(&recorded.commit, others);
                (files, others)
            });
            write_diff(&git, &base_commit, &recorded.commit, &diff)?;
            let summary = diff_summary(&git, base_commit, &recorded.commit)?;
            let history = &comparison.history;
            let found = by_hand::found_in(git.common_dir(), history, &recorded.commit)?;
            // Only this says that a conflict that is merged already is solved.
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
            Ok::<_, Error>((recorded, files, summary, taken, found))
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
    // First, because what follows can merge the task.
    if let Some((files, others)) = files {
        files.record(store, others)?;
    }
    let now = store.task(task.id)?;
    let lines = line_notes::follow(&now, git, (&summary, &recorded.commit)).await;
    store.record_result(task.id, taken, (&recorded, found), &summary, lines)?;
    Ok((recorded, summary))
}

/// Counts the changes of a task whose `commit` is recorded already against the start of `built_on`.
/// The conflict that the task has stays.
pub(crate) async fn compare_with(
    store: &mut EventStore,
    id: TaskId,
    git: &Arc<TaskGit>,
    (built_on, commit): (BuiltOn, &str),
    diff: &Path,
) -> Result<DiffSummary, Error> {
    let (of, start) = (git.clone(), built_on.start.clone());
    let (now, diff) = (commit.to_owned(), diff.to_path_buf());
    let compared = spawn_blocking(move || {
        let summary = diff_summary(&of, start, &now)?;
        write_diff(&of, &summary.base_commit, &now, &diff)?;
        Ok::<_, Error>(summary)
    });
    let summary = compared.await.expect("comparing does not panic")?;
    let now = store.task(id)?;
    let lines = line_notes::follow(&now, git, (&summary, commit)).await;
    let unsolved = now.update_conflict.map(|it| *it);
    store.record_start_found_later(id, (built_on, unsolved), summary.clone(), lines)?;
    Ok(summary)
}

/// With which commit the changes of a task are compared.
pub(crate) struct Comparison {
    task: Task,
    commits: BTreeMap<TaskId, Option<String>>,
    history: History,
    base_commit: String,
    left_out: LeftOut,
}

impl Comparison {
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

    /// Returns before the commit what the branch is built on by now, if that is not recorded yet.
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

/// `now` is a commit or a tree.
fn write_diff(git: &TaskGit, base_commit: &str, now: &str, diff: &Path) -> Result<(), Error> {
    let patch = git.diff(base_commit, now)?;
    write_private(diff, &patch).map_err(|source| {
        Error::failed(
            format!("could not write the diff {}", diff.display()),
            source,
        )
    })
}

/// Returns also what of it is from somebody else, as far as there are `files` to compare.
pub(crate) fn commit(
    git: &TaskGit,
    task: &Task,
    base_commit: &str,
    left_out: &LeftOut,
    history: &History,
    files: Option<&Files>,
) -> Result<(CommitRecorded, Difference), Error> {
    git.ensure_on_branch(&task.branch)?;
    let expected = history.expected();
    git.read_to_replace(&expected)?;
    git.add_changes(left_out)?;
    git.refuse_new_repositories(base_commit)?;
    // What somebody changes from now on is not in the commit.
    let others = match files {
        Some(files) => files.compare_staged(&git.write_tree()?),
        None => Difference::default(),
    };

    let unchanged = ["diff-index", "--cached", "--quiet", ALL_SUBMODULES, "HEAD"];
    // Without a commit now, the next commit would take the merge in.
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
    Ok((CommitRecorded { commit, created }, others))
}

/// If it `solves` a conflict, it is the merge with the base branch.
fn message(task: &Task, solves: bool) -> String {
    let (title, id) = (task.title(), task.id);
    let later = if let Some(conflict) = task.base_conflict().filter(|_| solves) {
        format!(" (conflict with {})", conflict.whose())
    } else if task.runs > 1 {
        format!(" (run {})", task.runs)
    } else {
        String::new()
    };
    format!("{title}{later}\n\nNook-Task: {id}")
}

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
    let skips_ci = tells_to_skip_ci(git, &base_commit, commit, Most::default())?;
    Ok(DiffSummary {
        base_commit,
        files,
        skips_ci,
    })
}

/// Parses `:<modes and objects> <status>` and `<path>` of every file, and then what
/// [`parse_numstat`] reads.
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

/// What an earlier run wrote is replaced.
fn write_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    private::create_parent(path)?;
    private::file()
        .write(true)
        .truncate(true)
        .open(path)?
        .write_all(contents)
}

/// Parses `<added>\t<deleted>\t<path>`, where both counts of a binary file are `-`.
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
