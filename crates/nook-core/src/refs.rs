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
//! A branch that moved forward to what GitHub has is recorded, but is no signal, whoever
//! moved it, see [`Snapshot::sort_out`]. A branch that only moved by commands in another
//! worktree is left out, see [`elsewhere`]. The default branch is not, because later tasks
//! take their settings from it. Nothing shows where a branch was created or deleted, so that
//! always counts, and what the agent told says who probably did it.
//!
//! The settings are compared in the same way, because a worktree shares them
//! too: the configuration, the hooks, the files in `info`, and which branch is
//! the default one. They decide what Git commits and reports, and what runs in
//! the worktrees of later tasks. So do the settings of the worktree itself. A result
//! that was found with changed settings cannot be trusted, so the task is an Error. Every later
//! task would run with those that the worktrees share, so Nook also [stops](crate::stop) the
//! project then, and a person starts it again.
//! [`GitSettings`] are also compared before each check, because an earlier one could
//! change them and put them back.
//!
//! Tasks run in parallel, so the branches of other tasks change too. A change
//! to a branch is expected if the task that owns it was active or was closed
//! in the meantime. The branch of a task that had already finished is compared
//! like any other, also if a person approved or rejected it in the meantime, because
//! that moves no branch. When Nook closes a task as merged, it deletes the branch or says in
//! the reason why not. A deletion by anybody else is reported.
//!
//! The snapshot is kept in the database from before the agent or the checks start until the
//! run ends. If the daemon stops while they run, the next one compares with it at
//! [`recovery`](crate::recovery), so that the changes reach a person after a retry too.

mod elsewhere;
pub(crate) mod event;
pub(crate) mod pulled;

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::Error;
use crate::branch::default_branch;
use crate::environment::Environment;
use crate::error::describe;
use crate::event::{HeardOfRefs, RefChange, RefsChanged, RefsRead, StateChanged};
use crate::git::{git, without_logins};
use crate::lock::ProjectLock;
use crate::paths::is_there;
use crate::stop::StoppedBy;
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};
use crate::task_git::sparse::PATTERNS;
use crate::task_git::{TaskGit, file_error, read_if_exists};
use crate::transition::Trigger;
use crate::worktree::was_branch_deleted;

use elsewhere::OtherWorktrees;

/// The name of the setting that holds the name of the default branch.
const DEFAULT_BRANCH: &str = "the default branch";

/// The names of the settings that only one worktree has: how those of its own configuration
/// begin, and the file that says where its repository is.
const WORKTREE_CONFIG: &str = "worktree config";
const COMMONDIR: &str = "commondir";

/// The files with the configuration that a clone has. The names of the settings in them begin with
/// that.
const CONFIGS: [&str; 2] = ["config", "config.worktree"];

/// How the keys of the settings begin that are about branches.
const BRANCHES: &str = "branch.";

/// The setting that names the commits whose parents Git leaves out.
const SHALLOW: &str = "shallow";

/// The refs that hold work in the clone of another project, apart from its stashes. What a fetch of
/// Nook changes is not among them. A fetch by a person can bring a tag, which looks the same as one
/// that somebody made there.
const OF_CLONE: [&str; 4] = ["refs/heads", "refs/notes", "refs/replace", "refs/tags"];

/// The Git settings that apply in the worktree of a task, apart from those of the user,
/// each with a hash of its value.
#[derive(Debug)]
pub struct GitSettings(BTreeMap<String, String>);

impl GitSettings {
    /// Reads the settings that the worktree of `git` has now.
    ///
    /// # Errors
    ///
    /// Fails if git cannot read the configuration or a file cannot be read.
    pub fn read(git: &TaskGit) -> Result<Self, Error> {
        // Git writes this section itself when it creates, pushes, or deletes a branch, and nothing
        // in it changes what is committed or run.
        let counts = |key: &str| !key.starts_with(BRANCHES);
        read_settings(git.common_dir(), git.git_dir(), counts).map(Self)
    }

    /// Fails if the worktree of `git` has other settings now.
    pub(crate) fn ensure_unchanged(&self, git: &TaskGit) -> Result<(), Error> {
        let changes = differences(&self.0, &Self::read(git)?.0);
        if changes.is_empty() {
            return Ok(());
        }
        let changes: Vec<String> = changes.iter().map(ToString::to_string).collect();
        Err(Error::other(format!(
            "Git settings changed since the agent started: {}",
            changes.join(", ")
        )))
    }
}

/// The branches, tags, and settings of a repository, and the states of the tasks that
/// may change the branches.
#[derive(Debug)]
pub(crate) struct Snapshot {
    /// What each ref holds, by its full name, and the default branch.
    refs: BTreeMap<String, String>,
    settings: Arc<GitSettings>,
    /// The tasks from then. How many runs each has tells one that ran in between and
    /// ended in the same state apart from one that did not run.
    tasks: BTreeMap<TaskId, Task>,
    /// Only those that existed, so that one that the agent adds does not count. `None` in
    /// one that was [`kept`](Self::kept), which does not know them, so that a branch that
    /// moved in another worktree counts too.
    others: Option<OtherWorktrees>,
}

impl Snapshot {
    /// Takes the snapshot that [`changes`](Self::changes) compares with, and keeps it
    /// for the run of the task `id`.
    ///
    /// `repo` is the Git directory of the original repository. A worktree
    /// would not do, because the agent can point it to another repository.
    /// `lock` is the lock file of the project, and `git` that of the worktree of the
    /// task, from [`TaskGit::reopen`].
    pub(crate) fn take(
        store: &mut EventStore,
        id: TaskId,
        lock: &Path,
        repo: &Path,
        git: &TaskGit,
    ) -> Result<Self, Error> {
        // Cleaning a task deletes its branch, and dropping one may commit to it.
        // Each records that as one step under the lock.
        let _lock = ProjectLock::acquire(lock)?;
        // The tasks come first here and last in `changes`, so that one that changed
        // its branch in between was active in one of them.
        let now = store.snapshot()?;
        let refs = read_refs(repo)?;
        let settings = GitSettings::read(git)?;
        let others = OtherWorktrees::find(git);
        let read = RefsRead {
            as_of: now.seq,
            refs: refs.clone(),
            settings: settings.0.clone(),
        };
        store.keep_refs_read(id, &read)?;
        Ok(Self {
            refs,
            settings: Arc::new(settings),
            tasks: now.tasks.into_iter().map(|task| (task.id, task)).collect(),
            others: Some(others),
        })
    }

    /// The snapshot that `read` is from, with the tasks from `store`.
    pub(crate) fn kept(store: &EventStore, read: RefsRead) -> Result<Self, Error> {
        Ok(Self {
            refs: read.refs,
            settings: Arc::new(GitSettings(read.settings)),
            tasks: store.tasks_after(read.as_of)?,
            others: None,
        })
    }

    /// The settings from then.
    pub(crate) fn settings(&self) -> &Arc<GitSettings> {
        &self.settings
    }

    /// The refs that differ from this snapshot, ordered by name, without the
    /// branches that tasks were expected to change and those that moved in another
    /// worktree. The parameters are those of [`take`](Self::take). Without `git`, only
    /// the refs are compared.
    pub(crate) fn changes(
        &self,
        store: &EventStore,
        lock: &Path,
        repo: &Path,
        git: Option<&TaskGit>,
    ) -> Result<Vec<RefChange>, Error> {
        let _lock = ProjectLock::acquire(lock)?;
        let mut changes = differences(&self.refs, &read_refs(repo)?);
        if let Some(git) = git {
            changes.extend(differences(&self.settings.0, &GitSettings::read(git)?.0));
        }
        let tasks = store.tasks()?;
        let mut unexpected = Vec::new();
        for change in changes {
            if !Self::is_expected(&self.tasks, &change, &tasks) && !self.moved_elsewhere(&change) {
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
        let moved = branch != default
            && self
                .others
                .as_ref()
                .is_some_and(|others| others.moved(change));
        if moved {
            tracing::info!(%change, "a branch moved in another worktree");
        }
        moved
    }

    /// Tells the branches among `changes` that somebody only pulled from the rest: they moved
    /// forward to what the remote of `repo` has. The remote is asked with `environment`, so
    /// this blocks, and the lock must not be held. If it does not answer, none was pulled.
    ///
    /// An agent cannot push to GitHub, so what is there is not from it. It could have pushed
    /// to another remote. So there, the branch must also have moved in another worktree, and
    /// the agent, of which this was `heard`, must have told of nothing that can do it.
    pub(crate) fn sort_out(
        &self,
        changes: Vec<RefChange>,
        heard: HeardOfRefs,
        repo: &Path,
        environment: &Environment,
    ) -> RefsChanged {
        let to_ask = self.to_ask(&changes, heard, repo, environment);
        let names = pulled::among(repo, environment, to_ask);
        let (pulled, changes) = { changes.into_iter() }.partition(|it| names.contains(&it.name));
        RefsChanged {
            changes,
            pulled,
            heard,
        }
    }

    /// Those of `changes` about which [`sort_out`](Self::sort_out) asks the remote, each with the commit
    /// to which its branch moved.
    pub(crate) fn to_ask<'a>(
        &self,
        changes: &'a [RefChange],
        heard: HeardOfRefs,
        repo: &Path,
        environment: &Environment,
    ) -> Vec<(&'a RefChange, &'a str)> {
        // With another setting, the remote can be another repository.
        if !{ changes.iter() }.all(|change| change.name.starts_with("refs/")) {
            return Vec::new();
        }
        let others = { self.others.as_ref() }.filter(|_| heard == HeardOfRefs::NoChange);
        let is_not_from_agent = |change: &&RefChange| {
            others.is_some_and(|others| others.moved(change))
                || pulled::is_from_github(repo, environment).unwrap_or_else(|error| {
                    let error = describe(&error);
                    tracing::warn!(error, "could not find out where the remote is");
                    false
                })
        };
        let asked = changes.iter().filter(is_not_from_agent);
        asked
            .filter_map(|change| Some((change, pulled::moved_forward(repo, change)?)))
            .collect()
    }

    /// Whether `change` is to the branch of one of `tasks` that is active, or that ran
    /// or was closed since the tasks were as `known`. After a merge, the branch has to be gone if
    /// Nook deleted it, and to be there if not.
    pub(crate) fn is_expected(
        known: &BTreeMap<TaskId, Task>,
        change: &RefChange,
        tasks: &[Task],
    ) -> bool {
        let Some(branch) = change.name.strip_prefix("refs/heads/") else {
            return false;
        };
        let mut owners = tasks.iter().filter(|task| task.branch == branch);
        owners.any(|task| {
            let before = known.get(&task.id);
            let changed = before.is_none_or(|before| {
                (before.state, before.state_event) != (task.state, task.state_event)
            });
            match task.state {
                // A task that was queued since then has no branch yet, unless it was
                // known before and is queued for a retry.
                TaskState::Waiting | TaskState::Queued => before.is_some() && changed,
                TaskState::Preparing | TaskState::Running | TaskState::Verifying => true,
                TaskState::NeedsReview
                | TaskState::Passed
                | TaskState::Failed
                | TaskState::Error => before
                    .is_none_or(|before| !before.state.is_finished() || before.runs != task.runs),
                TaskState::Cleaned | TaskState::Dropped => changed,
                TaskState::Merged => changed && change.new.is_none() == was_branch_deleted(task),
            }
        })
    }
}

/// Records what `changed`, as [`note`] does. Moves `task` to Error if it is Verifying and one
/// change [`stops`] it. A task whose agent failed keeps that reason. Returns the task.
pub(crate) fn record(
    store: &mut EventStore,
    task: Task,
    changed: RefsChanged,
) -> Result<Task, Error> {
    let stopped = why_stopped(&task, &changed);
    note(store, task.id, changed)?;
    match stopped {
        Some(reason) if task.state == TaskState::Verifying => {
            let change = StateChanged::new(task.state, Trigger::SettingsChanged, reason)?;
            store.change_state(task.id, change)
        }
        _ => Ok(task),
    }
}

/// Why `task` cannot go on after what `changed`, if one change [`stops`] it.
pub(crate) fn why_stopped(task: &Task, changed: &RefsChanged) -> Option<String> {
    if !{ changed.changes.iter() }.any(|change| stops(change, task)) {
        return None;
    }
    let listed: Vec<String> = changed.changes.iter().map(ToString::to_string).collect();
    Some(format!(
        "refs or Git settings outside the task branch changed while the task ran: {}",
        listed.join(", ")
    ))
}

/// What the reason of a task says if `error` kept Nook from comparing. No other run follows then.
pub(crate) fn why_not_compared(error: &Error) -> String {
    let why = describe(error);
    format!("could not find out whether Git settings changed: {why}")
}

/// Stops the project if one of `changes`, which were found after a run of the task `id`, would
/// also be there for every later task.
fn stop_project(store: &mut EventStore, id: TaskId, changes: &[RefChange]) -> Result<(), Error> {
    let task = store.task(id)?;
    let stay = { changes.iter() }.filter(|it| stops(it, &task) && !is_of_worktree(it));
    let listed: Vec<String> = stay.map(ToString::to_string).collect();
    if listed.is_empty() {
        return Ok(());
    }
    let reason = format!("while task {id} ran, {}", listed.join(", "));
    store.stop_project(StoppedBy::Nook, Some(reason))?;
    Ok(())
}

/// Whether `change` is to a setting that only the worktree of the task has.
fn is_of_worktree(change: &RefChange) -> bool {
    [COMMONDIR, PATTERNS].contains(&&*change.name) || change.name.starts_with(WORKTREE_CONFIG)
}

/// Records what `changed` for the last run of the task `id`, if there is anything and the run
/// has not recorded it yet. Stops the project if later tasks would run with a change that ends
/// this one.
pub(crate) fn note(store: &mut EventStore, id: TaskId, changed: RefsChanged) -> Result<(), Error> {
    if changed.changes.is_empty() && changed.pulled.is_empty() {
        return Ok(());
    }
    let history = store.history(id)?;
    let run = history.runs.last().expect("there is a run");
    // After a crash of the daemon, it is not known anymore what the agent said.
    let what = |changed: &RefsChanged| (changed.changes.clone(), changed.pulled.clone());
    let last = run.ref_changes.last();
    if last.is_none_or(|last| what(last) != what(&changed)) {
        let listed = |refs: &[RefChange]| {
            let refs: Vec<String> = refs.iter().map(ToString::to_string).collect();
            refs.join(", ")
        };
        let (others, pulled) = (listed(&changed.changes), listed(&changed.pulled));
        tracing::warn!(task = %id, changes = others, pulled, "refs changed");
        // Before anything that lets another task start.
        stop_project(store, id, &changed.changes)?;
        store.record_refs_changed(id, changed)?;
    }
    Ok(())
}

/// Whether `change` keeps `task` from being committed and checked: a setting, or
/// a ref that is now an alias of the task branch. The commit that Nook makes
/// would move such a ref.
pub(crate) fn stops(change: &RefChange, task: &Task) -> bool {
    let alias = format!("ref: refs/heads/{}", task.branch);
    !change.name.starts_with("refs/") || change.new == Some(alias)
}

/// What became of each entry of `before` that is not in `now`, and what is new there.
pub(crate) fn differences(
    before: &BTreeMap<String, String>,
    now: &BTreeMap<String, String>,
) -> Vec<RefChange> {
    let names = before
        .keys()
        .chain(now.keys().filter(|name| !before.contains_key(*name)));
    names
        .map(|name| RefChange {
            name: name.clone(),
            old: before.get(name).cloned(),
            new: now.get(name).cloned(),
        })
        .filter(|change| change.old != change.new)
        .collect()
}

/// Every branch and tag of `repo` and its default branch with what they hold, as in
/// [`RefChange`].
fn read_refs(repo: &Path) -> Result<BTreeMap<String, String>, Error> {
    let mut refs = list_refs(repo, &["refs/heads", "refs/tags"])?;
    // Depends on more than the settings of the repository, and decides which `nook.toml`
    // later tasks use.
    match default_branch(repo) {
        Ok(branch) => {
            refs.insert(DEFAULT_BRANCH.to_owned(), branch);
        }
        Err(Error::DefaultBranchNotFound) => {}
        Err(error) => return Err(error),
    }
    Ok(refs)
}

/// The refs that hold work in the clone of another project, whose Git directory is `common`, as
/// [`RefChange`] has them.
pub(crate) fn of_clone(common: &Path) -> Result<BTreeMap<String, String>, Error> {
    list_refs(common, &OF_CLONE)
}

/// The settings of the clone of another project, whose Git directory is `common`, as [`RefChange`]
/// has them, with those [of its branches](branch_of_setting). Nothing that they name is started.
///
/// Which commits a shallow clone has is left out, because a fetch of Nook can change it.
pub(crate) fn settings_of_clone(common: &Path) -> Result<BTreeMap<String, String>, Error> {
    let mut settings = read_settings(common, common, |_| true)?;
    // The settings of the clone alone would be there twice, because its files are in its first
    // worktree.
    settings.retain(|name, _| name != SHALLOW && !name.starts_with(WORKTREE_CONFIG));
    Ok(settings)
}

/// The branch that the setting `name` of a clone is about, if it is about one, such as what `git pull`
/// follows. Git starts no program because of such a setting when it looks at the files.
pub(crate) fn branch_of_setting(name: &str) -> Option<&str> {
    let in_file = |file: &str| name.strip_prefix(file)?.strip_prefix(' ');
    let key = CONFIGS.into_iter().find_map(in_file)?;
    let (branch, _) = key.strip_prefix(BRANCHES)?.rsplit_once('.')?;
    Some(branch)
}

/// The refs of `repo` that match one of `patterns` with what they hold, as in [`RefChange`].
fn list_refs(repo: &Path, patterns: &[&str]) -> Result<BTreeMap<String, String>, Error> {
    let format = "--format=%(refname) %(objectname) %(symref)";
    let args = [&["for-each-ref", format], patterns].concat();
    git(repo, &args)
        .text()?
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
        .ok_or_else(|| Error::git(&args.join(" "), "unexpected output"))
}

/// The settings in `common`, the Git directory that the worktrees of a repository share,
/// and in `own`, that of one of them. Each has a hash of its value, and a name without
/// logins. Those of the configuration are only the keys that `counts` holds for.
fn read_settings(
    common: &Path,
    own: &Path,
    counts: impl Fn(&str) -> bool,
) -> Result<BTreeMap<String, String>, Error> {
    let mut settings = BTreeMap::new();
    for (file, path) in [
        ("config", common.join("config")),
        ("config.worktree", common.join("config.worktree")),
        (WORKTREE_CONFIG, own.join("config.worktree")),
    ] {
        if !is_there(&path)? {
            continue;
        }
        let name = path.to_str().ok_or_else(|| Error::non_utf8_path(&path))?;
        let args = ["config", "--file", name, "--includes", "--null", "--list"];
        let mut values: BTreeMap<String, String> = BTreeMap::new();
        for entry in git(common, args).entries()? {
            let key = entry.lines().next().unwrap_or_default();
            if counts(key) {
                // As in `url.https://<token>@github.com/.insteadOf`. Keys that differ only
                // in the login share a hash, which still holds each of them.
                let name = format!("{file} {}", without_logins(key));
                let value = values.entry(name).or_default();
                value.push_str(&entry);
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
        (common, SHALLOW),
        // Where the repository is. Git looks for branches through it even if
        // `GIT_COMMON_DIR` is set.
        (own, COMMONDIR),
        // Says which files of the commit are not in the worktree, so no check sees them.
        (own, PATTERNS),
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

pub(crate) fn hash(content: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(content))
}
