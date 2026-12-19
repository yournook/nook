//! Detecting branches and tags that changed while the agent of a task ran.
//!
//! A task worktree shares its refs with the original repository, so an agent
//! can move any branch or tag from inside it (`docs/platform-behavior.md`,
//! section 6). Moving the default branch would change the `nook.toml`, and with it
//! the checks, of every later task. Nook compares the refs from before and
//! after the agent, and a task during which another ref changed is an Error.
//! Who changed the ref is not known: it may have been a person.
//!
//! Tasks run in parallel, so the branches of other tasks change too. A change
//! to a branch is expected if the task that owns it was active or was cleaned
//! in the meantime. The branch of a task that had already finished is compared
//! like any other.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use crate::Error;
use crate::event::{RefChange, RefsChanged, StateChanged};
use crate::git::{failure, run_git};
use crate::lock::ProjectLock;
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};
use crate::transition::Trigger;

/// The branches and tags of a repository, and the states of the tasks that may
/// change them.
#[derive(Debug)]
pub(crate) struct Snapshot {
    /// What each ref holds, by its full name.
    refs: BTreeMap<String, String>,
    states: HashMap<TaskId, TaskState>,
}

impl Snapshot {
    /// Takes the snapshot that [`changes`](Self::changes) compares with.
    ///
    /// `repo` is the Git directory of the original repository. A worktree
    /// would not do, because the agent can point it to another repository.
    /// `lock` is the lock file of the project.
    pub(crate) fn take(store: &EventStore, lock: &Path, repo: &Path) -> Result<Self, Error> {
        // Cleaning a task deletes its branch and records that as one step
        // under the lock.
        let _lock = ProjectLock::acquire(lock)?;
        // The states come first here and last in `changes`, so that a task
        // that changed its branch in between was active in one of them.
        let tasks = store.tasks()?;
        let states = tasks.iter().map(|task| (task.id, task.state)).collect();
        let refs = read(repo)?;
        Ok(Self { refs, states })
    }

    /// The refs that differ from this snapshot, ordered by name, without the
    /// branches that tasks were expected to change.
    pub(crate) fn changes(
        &self,
        store: &EventStore,
        lock: &Path,
        repo: &Path,
    ) -> Result<Vec<RefChange>, Error> {
        let _lock = ProjectLock::acquire(lock)?;
        let now = read(repo)?;
        let tasks = store.tasks()?;
        let mut changes = Vec::new();
        for (name, old) in &self.refs {
            let new = now.get(name);
            if new != Some(old) {
                changes.push(RefChange {
                    name: name.clone(),
                    old: Some(old.clone()),
                    new: new.cloned(),
                });
            }
        }
        for (name, new) in &now {
            if !self.refs.contains_key(name) {
                changes.push(RefChange {
                    name: name.clone(),
                    old: None,
                    new: Some(new.clone()),
                });
            }
        }
        changes.retain(|change| !self.is_expected(&change.name, &tasks));
        changes.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(changes)
    }

    /// Whether `name` is the branch of one of `tasks` that was active or was
    /// cleaned since this snapshot.
    fn is_expected(&self, name: &str, tasks: &[Task]) -> bool {
        let Some(branch) = name.strip_prefix("refs/heads/") else {
            return false;
        };
        tasks
            .iter()
            .filter(|task| task.branch == branch)
            .any(|task| match task.state {
                // A queued task has no branch yet.
                TaskState::Queued => false,
                TaskState::Preparing | TaskState::Running | TaskState::Verifying => true,
                TaskState::Passed | TaskState::Failed | TaskState::Error | TaskState::Cleaned => {
                    self.states.get(&task.id) != Some(&task.state)
                }
            })
    }
}

/// Records `changes`, if there are any, and moves `task` to Error if it is
/// Verifying. A task whose agent failed keeps that reason. Returns the task.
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
        "refs outside the task branch changed while the agent ran: {}",
        listed.join(", ")
    );
    tracing::warn!(task = %task.id, reason, "refs changed");
    store.record_refs_changed(task.id, RefsChanged { changes })?;
    if task.state != TaskState::Verifying {
        return Ok(task);
    }
    let change = StateChanged::new(task.state, Trigger::RefsChanged, reason)?;
    store.change_state(task.id, change)
}

/// Every branch and tag of `repo` with what it holds, as in [`RefChange`].
fn read(repo: &Path) -> Result<BTreeMap<String, String>, Error> {
    let args = [
        "for-each-ref",
        "--format=%(refname) %(objectname) %(symref)",
        "refs/heads",
        "refs/tags",
    ];
    run_git(repo, &args)?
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
        .ok_or_else(|| failure(&args, b"unexpected output"))
}
