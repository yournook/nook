//! Detecting branches, tags, and Git settings that changed while the agent or
//! the checks of a task ran.
//!
//! A task worktree shares its refs with the original repository, so an agent
//! can move any branch or tag from inside it (`docs/platform-behavior.md`,
//! section 6). Moving the default branch would change the `nook.toml`, and with it
//! the checks, of every later task. Nook compares the refs from before and
//! after the agent, and again after the checks. Who changed a ref is not known,
//! and often it was a person who pulled, so the task goes on. The change is a
//! signal that keeps the task from being Passed on its own.
//!
//! A branch that only moved by commands in another worktree is left out, see
//! [`elsewhere`]. The default branch is not, because later tasks take their
//! settings from it.
//!
//! The settings are compared in the same way, because a worktree shares them
//! too: the configuration, the hooks, the files in `info`, and which branch is
//! the default one. They decide what Git commits and reports, and what runs in
//! the worktrees of later tasks. So do the settings of the worktree itself. A result
//! that was found with changed settings cannot be trusted, so the task is an Error.
//! [`GitSettings`] are also compared before each check, because an earlier one could
//! change them and put them back.
//!
//! Tasks run in parallel, so the branches of other tasks change too. A change
//! to a branch is expected if the task that owns it was active or was closed
//! in the meantime. The branch of a task that had already finished is compared
//! like any other, also if a person approved or rejected it in the meantime, because
//! that moves no branch. When Nook closes a task as merged, it deletes the branch or says in
//! the reason why not. A deletion by anybody else is reported.

mod elsewhere;
pub(crate) mod event;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use crate::Error;
use crate::branch::{BranchError, default_branch};
use crate::event::{Event, RecordedEvent, RefChange, RefsChanged, StateChanged};
use crate::git::{failure, run_git, without_logins};
use crate::lock::ProjectLock;
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};
use crate::task_git::{TaskGit, TaskGitError, file_error, read_if_exists};
use crate::transition::Trigger;
use crate::worktree::was_branch_deleted;

use elsewhere::OtherWorktrees;

/// The name of the setting that holds the name of the default branch.
const DEFAULT_BRANCH: &str = "the default branch";

/// The Git settings that apply in the worktree of a task, apart from those of the user,
/// each with a hash of its value.
#[derive(Debug)]
pub struct GitSettings(BTreeMap<String, String>);

impl GitSettings {
    /// Reads the settings that the worktree of `git` has now.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Git`] if git cannot read the configuration, and
    /// [`Error::GitFile`] if a file cannot be read.
    pub fn read(git: &TaskGit) -> Result<Self, Error> {
        read_settings(git.common_dir(), git.git_dir()).map(Self)
    }

    /// Fails if the worktree of `git` has other settings now.
    pub(crate) fn ensure_unchanged(&self, git: &TaskGit) -> Result<(), Error> {
        let changes = differences(&self.0, &Self::read(git)?.0);
        if changes.is_empty() {
            return Ok(());
        }
        let changes: Vec<String> = changes.iter().map(ToString::to_string).collect();
        Err(TaskGitError::SettingsChanged {
            changes: changes.join(", "),
        }
        .into())
    }
}

/// The branches, tags, and settings of a repository, and the states of the tasks that
/// may change the branches.
#[derive(Debug)]
pub(crate) struct Snapshot {
    /// What each ref holds, by its full name, and the default branch.
    refs: BTreeMap<String, String>,
    settings: Arc<GitSettings>,
    /// The state of each task and since when, so that a task that ran in between
    /// and ended in the same state is told apart from one that did not run.
    states: HashMap<TaskId, (TaskState, SystemTime)>,
    /// Only those that existed, so that one that the agent adds does not count.
    others: OtherWorktrees,
}

impl Snapshot {
    /// Takes the snapshot that [`changes`](Self::changes) compares with.
    ///
    /// `repo` is the Git directory of the original repository. A worktree
    /// would not do, because the agent can point it to another repository.
    /// `lock` is the lock file of the project, and `git` that of the worktree of the
    /// task.
    pub(crate) fn take(
        store: &EventStore,
        lock: &Path,
        repo: &Path,
        git: &TaskGit,
    ) -> Result<Self, Error> {
        // Cleaning a task deletes its branch, and dropping one may commit to it.
        // Each records that as one step under the lock.
        let _lock = ProjectLock::acquire(lock)?;
        // The states come first here and last in `changes`, so that a task
        // that changed its branch in between was active in one of them.
        let tasks = store.tasks()?;
        let states = tasks
            .iter()
            .map(|task| (task.id, (task.state, task.state_since)))
            .collect();
        let refs = read_refs(repo)?;
        let settings = Arc::new(GitSettings::read(git)?);
        let others = OtherWorktrees::find(repo, git.git_dir())?;
        Ok(Self {
            refs,
            settings,
            states,
            others,
        })
    }

    /// The settings from then.
    pub(crate) fn settings(&self) -> &Arc<GitSettings> {
        &self.settings
    }

    /// The refs that differ from this snapshot, ordered by name, without the
    /// branches that tasks were expected to change and those that moved in another
    /// worktree. The parameters are those of [`take`](Self::take).
    pub(crate) fn changes(
        &self,
        store: &EventStore,
        lock: &Path,
        repo: &Path,
        git: &TaskGit,
    ) -> Result<Vec<RefChange>, Error> {
        let _lock = ProjectLock::acquire(lock)?;
        let mut changes = differences(&self.refs, &read_refs(repo)?);
        changes.extend(differences(&self.settings.0, &GitSettings::read(git)?.0));
        let tasks = store.tasks()?;
        let mut unexpected = Vec::new();
        for change in changes {
            if !self.is_expected(&change, &tasks, store)? && !self.moved_elsewhere(&change) {
                unexpected.push(change);
            }
        }
        unexpected.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(unexpected)
    }

    /// Whether `change` is a branch, other than the default one, that moved in
    /// another worktree.
    fn moved_elsewhere(&self, change: &RefChange) -> bool {
        let branch = change.name.strip_prefix("refs/heads/");
        let default = self.refs.get(DEFAULT_BRANCH).map(String::as_str);
        let moved = branch != default && self.others.moved(change);
        if moved {
            tracing::info!(%change, "a branch moved in another worktree");
        }
        moved
    }

    /// Whether `change` is to the branch of one of `tasks` that is active, or that ran
    /// or was closed since this snapshot. After a merge, the branch has to be gone if
    /// Nook deleted it, and to be there if not.
    fn is_expected(
        &self,
        change: &RefChange,
        tasks: &[Task],
        store: &EventStore,
    ) -> Result<bool, Error> {
        let Some(branch) = change.name.strip_prefix("refs/heads/") else {
            return Ok(false);
        };
        for task in tasks.iter().filter(|task| task.branch == branch) {
            let before = self.states.get(&task.id);
            let changed = before != Some(&(task.state, task.state_since));
            let expected = match task.state {
                // A task that was queued since then has no branch yet, unless it was
                // known before and is queued for a retry.
                TaskState::Queued => before.is_some() && changed,
                TaskState::Preparing | TaskState::Running | TaskState::Verifying => true,
                TaskState::NeedsReview
                | TaskState::Passed
                | TaskState::Failed
                | TaskState::Error => match before {
                    Some((state, since)) if state.is_finished() => {
                        has_run_since(&store.events(task.id)?, *since)
                    }
                    _ => true,
                },
                TaskState::Cleaned | TaskState::Dropped => changed,
                TaskState::Merged => changed && change.new.is_none() == was_branch_deleted(task),
            };
            if expected {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// Records `changes`, if there are any and the run has not recorded them yet.
/// Moves `task` to Error if it is Verifying and one of them [`stops`] it. A
/// task whose agent failed keeps that reason. Returns the task.
pub(crate) fn record(
    store: &mut EventStore,
    task: Task,
    changes: Vec<RefChange>,
) -> Result<Task, Error> {
    if changes.is_empty() {
        return Ok(task);
    }
    let listed: Vec<String> = changes.iter().map(ToString::to_string).collect();
    let reason = format!(
        "refs or Git settings outside the task branch changed while the task ran: {}",
        listed.join(", ")
    );
    let stopped = changes.iter().any(|change| stops(change, &task));
    if last_of_run(&store.events(task.id)?) != Some(changes.as_slice()) {
        tracing::warn!(task = %task.id, reason, "refs changed");
        store.record_refs_changed(task.id, RefsChanged { changes })?;
    }
    if task.state != TaskState::Verifying || !stopped {
        return Ok(task);
    }
    let change = StateChanged::new(task.state, Trigger::SettingsChanged, reason)?;
    store.change_state(task.id, change)
}

/// Whether `change` keeps `task` from being committed and checked: a setting, or
/// a ref that is now an alias of the task branch. The commit that Nook makes
/// would move such a ref.
fn stops(change: &RefChange, task: &Task) -> bool {
    let alias = format!("ref: refs/heads/{}", task.branch);
    !change.name.starts_with("refs/") || change.new == Some(alias)
}

/// Whether the task whose `events` these are started another run after `since`.
fn has_run_since(events: &[RecordedEvent], since: SystemTime) -> bool {
    events.iter().any(|recorded| {
        recorded.recorded_at > since
            && matches!(&recorded.event, Event::StateChanged(change) if change.starts_run())
    })
}

/// The changes that the run in which `events` end recorded last.
fn last_of_run(events: &[RecordedEvent]) -> Option<&[RefChange]> {
    events
        .iter()
        .rev()
        .take_while(
            |recorded| !matches!(&recorded.event, Event::StateChanged(change) if change.starts_run()),
        )
        .find_map(|recorded| match &recorded.event {
            Event::RefsChanged(changed) => Some(changed.changes.as_slice()),
            _ => None,
        })
}

/// Every change in `events`, which are those of one task. Those of earlier runs
/// are among them, so that a recheck or a retry does not hide them.
pub(crate) fn recorded(events: Vec<RecordedEvent>) -> Vec<RefChange> {
    events
        .into_iter()
        .filter_map(|recorded| match recorded.event {
            Event::RefsChanged(changed) => Some(changed.changes),
            _ => None,
        })
        .flatten()
        .collect()
}

/// What became of each entry of `before` that is not in `now`, and what is new there.
fn differences(
    before: &BTreeMap<String, String>,
    now: &BTreeMap<String, String>,
) -> Vec<RefChange> {
    let names = before
        .keys()
        .chain(now.keys().filter(|name| !before.contains_key(*name)));
    names
        .map(|name| RefChange {
            // As in `url.https://<token>@github.com/.insteadOf`.
            name: without_logins(name),
            old: before.get(name).cloned(),
            new: now.get(name).cloned(),
        })
        .filter(|change| change.old != change.new)
        .collect()
}

/// Every branch and tag of `repo` and its default branch with what they hold, as in
/// [`RefChange`].
fn read_refs(repo: &Path) -> Result<BTreeMap<String, String>, Error> {
    let args = [
        "for-each-ref",
        "--format=%(refname) %(objectname) %(symref)",
        "refs/heads",
        "refs/tags",
    ];
    let mut refs: BTreeMap<String, String> = run_git(repo, &args)?
        .lines()
        .map(|line| {
            // A ref name contains no space.
            let mut fields = line.splitn(3, ' ');
            let (name, object, target) = (fields.next()?, fields.next()?, fields.next()?);
            // Compared by its target: a branch that was made an alias of the
            // task branch holds the same commit until the task branch moves.
            let value = if target.is_empty() {
                object.to_owned()
            } else {
                format!("ref: {target}")
            };
            Some((name.to_owned(), value))
        })
        .collect::<Option<_>>()
        .ok_or_else(|| failure(&args, b"unexpected output"))?;
    // Depends on more than the settings of the repository, and decides which `nook.toml`
    // later tasks use.
    match default_branch(repo) {
        Ok(branch) => {
            refs.insert(DEFAULT_BRANCH.to_owned(), branch);
        }
        Err(Error::Branch(BranchError::DefaultBranchNotFound)) => {}
        Err(error) => return Err(error),
    }
    Ok(refs)
}

/// The settings in `common`, the Git directory that the worktrees of a repository share,
/// and in `own`, that of one of them. Each has a hash of its value.
fn read_settings(common: &Path, own: &Path) -> Result<BTreeMap<String, String>, Error> {
    let mut settings = BTreeMap::new();
    for (file, path) in [
        ("config", common.join("config")),
        ("config.worktree", common.join("config.worktree")),
        ("worktree config", own.join("config.worktree")),
    ] {
        if !path.exists() {
            continue;
        }
        let name = path
            .to_str()
            .ok_or_else(|| Error::NonUtf8Path { path: path.clone() })?;
        let args = ["config", "--file", name, "--includes", "--null", "--list"];
        let mut values: BTreeMap<String, String> = BTreeMap::new();
        for entry in run_git(common, &args)?.split_terminator('\0') {
            let key = entry.lines().next().unwrap_or_default();
            // Git writes this section itself when it creates, pushes, or deletes
            // a branch, and nothing in it changes what is committed or run.
            if !key.starts_with("branch.") {
                let value = values.entry(format!("{file} {key}")).or_default();
                value.push_str(entry);
                value.push('\0');
            }
        }
        settings.extend(
            values
                .into_iter()
                .map(|(key, value)| (key, hash(value.as_bytes()))),
        );
    }
    for (dir, file) in [
        (common, "info/attributes"),
        (common, "info/exclude"),
        // Names the commits whose parents Git leaves out.
        (common, "shallow"),
        // Where the repository is. Git looks for branches through it even if
        // `GIT_COMMON_DIR` is set.
        (own, "commondir"),
    ] {
        if let Some(value) = value_of(&dir.join(file))? {
            settings.insert(file.to_owned(), value);
        }
    }
    let hooks = common.join("hooks");
    match fs::read_dir(&hooks) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(|error| file_error(&hooks, &error))?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(".sample") || entry.path().is_dir() {
                    continue;
                }
                if let Some(value) = value_of(&entry.path())? {
                    settings.insert(format!("hooks/{name}"), value);
                }
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(file_error(&hooks, &error)),
    }
    Ok(settings)
}

/// What a setting holds that is the file at `path`, or `None` if there is none. Git runs a
/// hook only if it is executable, so the mode counts. Anything but a file is not read: a
/// FIFO would wait for a writer.
fn value_of(path: &Path) -> Result<Option<String>, Error> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(file_error(path, &error)),
    };
    if !metadata.is_file() {
        return Ok(Some("not a file".to_owned()));
    }
    let executable = metadata.permissions().mode() & 0o111;
    let content = read_if_exists(path)?;
    Ok(content.map(|mut content| {
        content.extend(executable.to_be_bytes());
        hash(&content)
    }))
}

fn hash(content: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(content))
}
