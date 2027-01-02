//! Each step takes what it needs from the step before, so a run can also start later than at the
//! first one: a retry goes on in the worktree of the earlier runs, a conversation begins with the
//! agent, and a recheck runs only the checks.

pub(crate) mod move_branch;
pub(crate) mod plain;
mod solve;
pub(crate) mod take_in;

use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use tokio::task::spawn_blocking;
use tokio::time::sleep;

use self::take_in::TakenIn;
use crate::Error;
use crate::records::activity::Watch;
use crate::records::config::{self, LoadedConfig};
use crate::records::conversation;
use crate::records::github_base::Known;
use crate::records::stop;
use crate::records::store::{EventStore, Stores};
use crate::records::task::earlier_checks::EarlierChecks;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskState};
use crate::records::task_log;
use crate::records::transition::Trigger;
use crate::repository::bases::is_ancestor;
use crate::repository::changes::{self, Changes, Compared};
use crate::repository::no_push::without_push;
use crate::repository::prepared::made::LeftOut;
use crate::repository::project::ProjectName;
use crate::repository::task_git::TaskGit;
use crate::repository::task_git::sparse::staged::{Expected, Merging};
use crate::run::account::Accounts;
use crate::run::agent::{self, AgentRun, Left, Ran, Ready, Talked};
use crate::run::by_hand;
use crate::run::by_hand::files::{self, FilesAt};
use crate::run::check::{self, CheckRun};
use crate::run::commit;
use crate::run::interruption::Interruption;
use crate::run::operation::{Hooks, RefWatch};
use crate::run::recheck;
use crate::run::refs::{self, pulled};
use crate::run::resume;
use crate::run::retry::{self, Found};
use crate::run::shell::{Terminals, Unused};
use crate::run::start::base::{Asked, Chosen};
use crate::run::start::{Start, Starts, unrecorded};
use crate::run::terminal::Host;
use crate::run::worktree::making::Making;
use crate::run::worktree::rest::Keeper;
use crate::run::worktree::{self, Preparation, Teardown};
use crate::system::environment::Environment;
use crate::system::error::describe;
use crate::system::exclusive::Line;
use crate::system::lock::ProjectLock;
use crate::system::paths::{NookDir, is_there};
use crate::system::supervisor::Supervisor;
use nook_protocol::event::{
    CommitRecorded, DiffSummary, RecordedEvent, RefsChanged, StateChanged, WorktreeCreated,
};
use nook_protocol::limit::GateLimit;
use nook_protocol::task::event::StartedBy;

/// How often to look whether something else still works in the repository.
const POLL: Duration = Duration::from_millis(50);

/// One run, with the configuration as it was when the run started. The first run and a retry start
/// a task in Preparing, a conversation in Running, and a recheck in Verifying.
#[derive(Debug)]
pub(crate) struct TaskRun<'a> {
    pub(crate) nook: &'a NookDir,
    pub(crate) stores: &'a Stores,
    pub(crate) supervisor: &'a Arc<Supervisor>,
    pub(crate) line: &'a Line,
    pub(crate) hooks: &'a Hooks,
    pub(crate) accounts: &'a Accounts,
    pub(crate) terminals: &'a Arc<Terminals>,
    pub(crate) interruption: &'a Interruption,
    pub(crate) project: &'a ProjectName,
    pub(crate) git_dir: PathBuf,
    /// The settings of the default branch and `~/.nook/nook.toml`.
    pub(crate) loaded: LoadedConfig,
    /// The one of the daemon, with the `[env]` of the project.
    pub(crate) environment: Environment,
    /// The one of the daemon, for talking to GitHub.
    pub(crate) daemon_environment: &'a Environment,
    /// What came of asking GitHub for the base branch before the settings were read.
    pub(crate) asked: Asked,
}

#[derive(Debug, Clone, Copy)]
struct Checked<'a> {
    commit: &'a str,
    changes: &'a DiffSummary,
    loaded: &'a LoadedConfig,
    earlier: EarlierChecks<'a>,
    /// The run before, if its finished checks keep their results.
    goes_on_from: Option<u32>,
}

impl<'a> Checked<'a> {
    /// For an agent whose run began with `history`.
    fn after(
        (recorded, changes): &'a (CommitRecorded, DiffSummary),
        loaded: &'a LoadedConfig,
        history: &'a History,
    ) -> Self {
        Self {
            commit: &recorded.commit,
            changes,
            loaded,
            earlier: history.earlier_checks(),
            goes_on_from: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Around<'a> {
    history: &'a Arc<History>,
    loaded: &'a LoadedConfig,
    base_commit: &'a str,
    /// Gets what the agent changes.
    changes: &'a changes::Shared,
}

/// The repository before the agent of a run, or the checks of a recheck.
#[derive(Debug)]
struct Before {
    refs: Arc<refs::Snapshot>,
    git: Arc<TaskGit>,
    /// A merge that an earlier run left in a sparse checkout.
    merging: Option<Arc<Merging>>,
    /// What the agent has said about refs since then.
    heard: RefWatch,
}

impl TaskRun<'_> {
    /// If the task is interactive, its agent runs on the terminal of `host`, which is taken then.
    /// `changes` gets what it changes.
    pub(crate) async fn run(
        &self,
        store: &mut EventStore,
        task: &Task,
        host: &mut Option<Host>,
        changes: &changes::Shared,
    ) -> Result<(), Error> {
        let watch = host.as_ref().map(|host| host.watch.clone());
        let watch = watch.unwrap_or_default();
        watch.follow(self.logs(task));
        if task.state == TaskState::Verifying {
            // No agent runs, so a client that attaches must not wait for one.
            *host = None;
            watch.follow(self.check_logs(task, &store.history(task.id)?));
            // In a box, because each of those around it would hold a copy.
            return Box::pin(self.recheck(store, task)).await;
        }
        let events = store.events(task.id)?;
        let history = Arc::new(History::read(events.clone()));
        let mut loaded = history.settings(&self.loaded);
        with_given_limits(&mut loaded, &history.limits);
        store.record_config(task.id, (&loaded).into())?;
        let (prompt, if_gone) = self.prompt(task, &history, &events)?;
        let agent = loaded.config.agent(history.agent())?;
        // Looked for before a worktree is made for nothing, and again just before the agent starts.
        if !history.is_ready()
            && if_gone.is_none()
            && let Some(conversation) = history.goes_on_in()
            && let Some(reason) = resume::is_gone(
                conversation,
                agent,
                self.accounts,
                &self.environment,
                history.talks(),
            )
            .await
        {
            let gone = StateChanged::new(TaskState::Preparing, Trigger::ConversationGone, reason)?;
            return store.change_state(task.id, gone).map(drop);
        }
        let Some(base_commit) = self.open_worktree(task).await? else {
            return Ok(());
        };
        // Not only before the agent, because the setup works in the same worktree.
        if history.has_recorded_worktree() {
            self.ensure_may_start(store, task).await?;
        } else {
            // Nook has just made it, so there is nothing to compare its files with.
            files::keep(store, task.id, Some(&self.place())).await?;
            self.ensure_branch_may_start(store, task, None).await?;
        }
        let ready = self.make_ready(store, task, &history, &loaded).await;
        // The setup can commit too, also if it failed.
        by_hand::left::note(store, &self.git_dir, task.id, None).await;
        ready?;
        let run = AgentRun {
            task,
            project: self.project,
            repo: &self.git_dir,
            place: Some(self.place()),
            agent,
            prompt: prompt.as_deref(),
            conversation: history.goes_on_in(),
            if_gone: if_gone.as_deref(),
            anew_because: None,
            environment: &self.environment.of_task(task.id, self.project),
            accounts: self.accounts,
            logs: &self.logs(task),
            hooks: self.hooks,
            // Only known once the repository was looked at.
            refs: &RefWatch::default(),
            watch: &watch,
            look: agent::LOOK,
        };
        let around = Around {
            history: &history,
            loaded: &loaded,
            base_commit: &base_commit,
            changes,
        };
        let ended = Box::pin(self.run_agent(store, run, around, host)).await?;
        let Some((ended, before)) = ended else {
            return Ok(());
        };
        let refs = self.changed_refs(&ended, &before).await?;
        let task = refs::record(store, ended, refs)?;
        if task.state == TaskState::Verifying {
            let checks = self.verify(store, &task, around, before, &watch);
            Box::pin(checks).await?;
        }
        Ok(())
    }

    /// Returns the task, and what the repository was before the agent. `None` if nothing is left to
    /// compare or to do.
    async fn run_agent(
        &self,
        store: &mut EventStore,
        mut run: AgentRun<'_>,
        around: Around<'_>,
        host: &mut Option<Host>,
    ) -> Result<Option<(Task, Before)>, Error> {
        let Around {
            history,
            loaded,
            base_commit,
            changes,
        } = around;
        let task = run.task;
        let talks = host.is_some() && history.talks();
        // The preparation may just have recorded it.
        let placed = store.history(task.id)?.placed;
        let left_out = LeftOut::new(&loaded.config.worktree, placed.as_ref());
        // If such an agent fails, only that nothing changed says that it did not begin.
        let hook = run.agent.kind.and_then(|kind| kind.hook());
        let is_silent = hook.is_some_and(|hook| hook.is_often_silent);
        loop {
            let own = run.environment;
            let look = || async {
                let before = self.look_before(task).await?;
                if talks || is_silent {
                    let kept = self.watch_changes(task, base_commit, history, &left_out, changes);
                    match kept.await {
                        // The agent can work without this, but nobody knows what it changed.
                        Err(error) if !talks => {
                            let error = describe(&error);
                            tracing::warn!(task = %task.id, error, "could not keep the files");
                        }
                        kept => kept?,
                    }
                }
                let environment = self.environment_of_agent(own, task).await?;
                // Last, because everything before takes its time.
                self.ensure_may_start(&mut self.stores.open(self.project)?, task)
                    .await?;
                Ok((before, environment))
            };
            let cancel = self.interruption();
            let ready = agent::get_ready(self.supervisor, store, &mut run, talks, cancel, look);
            let Some((given, (before, environment))) = ready.await? else {
                return Ok(None);
            };
            let ready = Ready {
                run: AgentRun {
                    environment: &environment,
                    refs: &before.heard,
                    ..run.clone()
                },
                given,
            };
            // If that was checked already. An agent that solves a conflict before the gates can
            // have committed that itself.
            let checked = if history.solves() {
                Some((Trigger::SolvingFailed, None))
            } else {
                let commit = history.before.commit.clone().map(Some);
                history.if_unchanged.zip(commit)
            };
            let unchanged = async {
                let (trigger, commit) = checked?;
                let is_unchanged =
                    self.is_unchanged(task, commit, left_out.clone(), &before, history.expected());
                is_unchanged.await.then_some(trigger)
            };
            let compared = Box::pin(self.compare(task, changes, &before, history.expected()));
            let ran = if let Some(host) = host.take_if(|_| talks) {
                let (supervisor, cancel) = (self.supervisor, self.interruption());
                let left = || self.left(task, history, compared);
                let conversation =
                    agent::converse(supervisor, store, ready, host, cancel, left, unchanged);
                let Talked {
                    task,
                    is_checked_anyway,
                } = Box::pin(conversation).await?;
                if is_checked_anyway {
                    self.interruption.ends_with_conversation(store, &task);
                }
                let task = Box::new(task);
                let is_compared = task.state == TaskState::Dropped;
                Ran::Over { task, is_compared }
            } else {
                // If this is not compared, the next agent gets the text again.
                let is_changed =
                    async { self.is_free().await && compared.await == Compared::Changed };
                let refs = self.changed_refs(task, &before);
                let (supervisor, cancel) = (self.supervisor, self.interruption());
                let work = agent::run(
                    supervisor, store, ready, cancel, is_changed, unchanged, refs,
                );
                Box::pin(work).await?
            };
            match ran {
                Ran::Over { task, is_compared } => {
                    return Ok((!is_compared).then_some((*task, before)));
                }
                Ran::Anew(reason) => {
                    run.start_anew(&reason);
                }
            }
        }
    }

    async fn ensure_may_start(&self, store: &mut EventStore, task: &Task) -> Result<(), Error> {
        self.ensure_branch_may_start(store, task, Some(&self.place()))
            .await
    }

    async fn ensure_branch_may_start(
        &self,
        store: &mut EventStore,
        task: &Task,
        place: Option<&FilesAt<'_>>,
    ) -> Result<(), Error> {
        // If this fails, the task can be back where it was.
        let base = self.loaded.base_branch();
        by_hand::start::ensure_may_start(store, &self.git_dir, base, task.id, place).await
    }

    fn place(&self) -> FilesAt<'_> {
        FilesAt {
            nook: self.nook,
            project: self.project,
            repo: &self.git_dir,
            in_gates: false,
        }
    }

    /// Takes in the base branch before the checks, and lets the agent solve a conflict with that
    /// once.
    async fn verify(
        &self,
        store: &mut EventStore,
        task: &Task,
        around: Around<'_>,
        before: Before,
        watch: &Watch,
    ) -> Result<(), Error> {
        let Around {
            history,
            loaded,
            base_commit,
            ..
        } = around;
        let own = self.commit(store, task, base_commit, &loaded.config.worktree, &before);
        let mut own = own.await?;
        let taken_in = self.take_base_in(store, task, loaded, &before, &mut own);
        let now = match taken_in.await? {
            TakenIn::Nothing => None,
            TakenIn::Merged(recorded, changes) => Some((recorded, changes)),
            TakenIn::Conflict(conflict) => {
                // The next agent is compared with what is there when it starts, so changes from
                // before would be lost.
                let refs = self.changed_refs(task, &before).await?;
                let compared = refs::record(store, task.clone(), refs)?;
                if compared.state != TaskState::Verifying {
                    return Ok(());
                }
                let asked = self.ask_to_solve(store, task, loaded, &before.git, *conflict);
                if let Some(task) = asked.await? {
                    let solved = self.solve_and_check(store, &task, around, before, watch);
                    return Box::pin(solved).await;
                }
                None
            }
        };
        let checked = Checked::after(now.as_ref().unwrap_or(&own), loaded, history);
        self.run_checks(store, task, checked, &before).await
    }

    /// `before` is what the repository was before the last agent.
    async fn solve_and_check(
        &self,
        store: &mut EventStore,
        task: &Task,
        around: Around<'_>,
        before: Before,
        watch: &Watch,
    ) -> Result<(), Error> {
        store.forget_refs_read(task.id)?;
        drop(before);
        let Some(solved) = self.solve(store, task, around, watch).await? else {
            return Ok(());
        };
        let checked = Checked::after(&solved.commit, around.loaded, &solved.history);
        self.run_checks(store, &solved.task, checked, &solved.before)
            .await
    }

    async fn make_ready(
        &self,
        store: &mut EventStore,
        task: &Task,
        history: &History,
        loaded: &LoadedConfig,
    ) -> Result<(), Error> {
        if !history.is_ready() {
            return self.prepare(store, task, history).await;
        }
        if !self.has_to_set_up(store, task).await? {
            return Ok(());
        }
        let (id, worktree, git_dir) = (task.id, task.worktree.clone(), self.git_dir.clone());
        let index = self.nook.task_index(self.project, id);
        let opened = spawn_blocking(move || TaskGit::reopen(id, &git_dir, &worktree, index));
        let git = opened.await.expect("opening the worktree does not panic")?;
        self.set_up_again(store, task, loaded, &Arc::new(git)).await
    }

    /// What the agent is told in the run that `events` end in, or `None` if the user says it on the
    /// terminal. The second text is for a new conversation if the one in which it goes on is gone,
    /// or `None` if the user decides then.
    fn prompt(
        &self,
        task: &Task,
        history: &History,
        events: &[RecordedEvent],
    ) -> Result<(Option<String>, Option<String>), Error> {
        let logs = self.nook.task_logs(self.project, task.id);
        let goes_on = history.goes_on_in().is_some();
        if let Some(opening) = retry::opening::opening(task, &logs, events) {
            return Ok(if goes_on {
                (Some(opening.goes_on), Some(opening.starts_anew))
            } else {
                (Some(opening.starts_anew), None)
            });
        }
        let prompt = if goes_on {
            resume::opening(task, &logs, events)
        } else {
            conversation::opening(task, &logs, events).or_else(|| history.prompt())
        };
        if prompt.is_none() && !history.talks() {
            let id = task.id;
            return Err(Error::other(format!("task {id} has no recorded prompt")));
        }
        Ok((prompt, history.prompt_if_gone()))
    }

    /// The next run of the task, or the same one if an earlier daemon stopped during its checks.
    /// The worktree was prepared with the settings of the first run, so they are kept and the rest
    /// is read again. If the user gave the checks that did not finish more time, only those run.
    async fn recheck(&self, store: &mut EventStore, task: &Task) -> Result<(), Error> {
        let mut history = store.history(task.id)?;
        let mut loaded = self.loaded.clone();
        if let Some(worktree) = history.worktree() {
            loaded.config.worktree.clone_from(worktree);
        }
        with_given_limits(&mut loaded, &history.limits);
        store.record_config(task.id, (&loaded).into())?;
        if self.has_to_set_up(store, task).await? {
            let task = self.set_up_to_check(store, task, &loaded).await?;
            if task.state != TaskState::Verifying {
                return Ok(());
            }
        }
        // A run whose checks begin again can be in a stopped project.
        let cancel = pin!(self.interruption());
        stop::wait_until_started(self.supervisor, store, "running the checks", cancel).await?;
        let before = self.look_before(task).await?;
        if let Some(update) = history.update.clone() {
            let config = &loaded.config.worktree;
            let left_out = LeftOut::new(config, history.placed.as_ref());
            let update = (&update, &left_out);
            if self.bring_in(store, task, &before.git, update).await? {
                let start = history.base_commit.as_deref().unwrap_or_default();
                self.commit(store, task, start, config, &before).await?;
                history = store.history(task.id)?;
            }
        } else if history.taken.is_some() {
            let config = &loaded.config.worktree;
            let start = history.base_commit.as_deref().unwrap_or_default();
            self.commit(store, task, start, config, &before).await?;
            history = store.history(task.id)?;
        }
        let (commit, changes) = recheck::verified(task.id, &history)?;
        let checked = Checked {
            commit,
            changes,
            loaded: &loaded,
            earlier: history.earlier_checks(),
            goes_on_from: history.goes_on_from,
        };
        self.run_checks(store, task, checked, &before).await
    }

    /// Returns the commit that the branch started at, or `None` if the task waits again because the
    /// changes that it needs conflict.
    async fn open_worktree(&self, task: &Task) -> Result<Option<String>, Error> {
        let lock = self.nook.project_lock(self.project);
        let index = self.nook.task_index(self.project, task.id);
        let (git_dir, base) = (self.git_dir.clone(), self.loaded.base_branch().to_owned());
        let (task, environment) = (task.clone(), self.daemon_environment.clone());
        let (nook, project) = (self.nook.clone(), self.project.clone());
        let supervisor = Arc::clone(self.supervisor);
        let interruption = self.interruption.clone();
        let (loaded, asked) = (self.loaded.clone(), self.asked);
        with_store(self.stores, self.project, move |store| {
            let making = Making {
                lock: &lock,
                repo: &git_dir,
                task: &task,
                keeper: Keeper {
                    nook: &nook,
                    project: &project,
                    id: task.id,
                    runs: task.runs,
                    supervisor: &supervisor,
                },
                interruption: &interruption,
            };
            let (history, found) = {
                let _lock = ProjectLock::acquire(&lock)?;
                let history = unrecorded::complete(store, &git_dir, &task, Some(making.keeper))?;
                let found = history.find_worktree(&git_dir, &task, index)?;
                (history, found)
            };
            let base_commit = match found {
                Found::Worktree { base_commit } => {
                    if history.has_recorded_worktree() {
                        return Ok(Some(base_commit));
                    }
                    // The daemon was killed between restoring the worktree and recording that.
                    base_commit
                }
                Found::Branch { base_commit } => {
                    worktree::restore(store, &making)?;
                    base_commit
                }
                Found::Nothing => {
                    let chosen = Chosen::find(&nook, &project, &git_dir, &loaded, asked)?;
                    let starts = Starts {
                        repo: &git_dir,
                        base: &base,
                        on_github: chosen.on_github(),
                        environment: &environment,
                    };
                    let built_on = match starts.find(store, &task)? {
                        Start::Conflict(conflict) => {
                            store.record_start_conflict(task.id, conflict)?;
                            return Ok(None);
                        }
                        Start::At(built_on) => built_on,
                    };
                    let start = built_on.start.clone();
                    unrecorded::create(store, &making, built_on, chosen.why(&start))?;
                    return Ok(Some(start));
                }
            };
            let created = WorktreeCreated {
                base_commit: base_commit.clone(),
                contains: history.contains,
                from_github: None,
                base: None,
            };
            store.record_worktree_created(task.id, created)?;
            Ok(Some(base_commit))
        })
        .await
    }

    /// The worktree of the user.
    async fn main_worktree(&self) -> Result<PathBuf, Error> {
        let lock = self.nook.project_lock(self.project);
        let git_dir = self.git_dir.clone();
        spawn_blocking(move || worktree::main_worktree(&lock, &git_dir))
            .await
            .expect("finding the main worktree does not panic")
    }

    async fn prepare(
        &self,
        store: &mut EventStore,
        task: &Task,
        history: &History,
    ) -> Result<(), Error> {
        let repo = self.main_worktree().await?;
        let preparation = Preparation {
            nook: self.nook,
            task,
            project: self.project,
            repo: &repo,
            config: &self.loaded.config.worktree,
            earlier: history.placed.as_ref(),
            has_run: history.has_run_here,
            environment: &self.environment,
            logs: &self.logs(task),
            place: Some(self.place()),
        };
        worktree::prepare(self.supervisor, store, preparation, self.interruption()).await?;
        // Usually there is no such note.
        let _ = std::fs::remove_file(self.nook.setup_again(self.project, task.id));
        Ok(())
    }

    /// Whether nook has removed output since that the setup may have made. Waits then until the
    /// project is not stopped.
    async fn has_to_set_up(&self, store: &mut EventStore, task: &Task) -> Result<bool, Error> {
        if !is_there(&self.nook.setup_again(self.project, task.id))? {
            return Ok(false);
        }
        let cancel = pin!(self.interruption());
        stop::wait_until_started(self.supervisor, store, "the setup", cancel).await?;
        Ok(true)
    }

    /// The setup can run what the agent wrote, so what it changes in the repository is recorded.
    /// Returns the task, which is an Error if that stops it.
    ///
    /// Done before the checks wait for the start of their project, because what a person changes
    /// meanwhile is not from the task.
    async fn set_up_to_check(
        &self,
        store: &mut EventStore,
        task: &Task,
        loaded: &LoadedConfig,
    ) -> Result<Task, Error> {
        let before = self.look_before(task).await?;
        let set_up = self.set_up_again(store, task, loaded, &before.git).await;
        by_hand::left::note(store, &self.git_dir, task.id, None).await;
        let changed = self.changed_refs(task, &before).await;
        if let Err(error) = set_up {
            // Why the setup failed is the reason of the task.
            if let Ok(changed) = changed {
                refs::note(store, task.id, changed)?;
            }
            return Err(error);
        }
        let task = refs::record(store, task.clone(), changed?)?;
        store.forget_refs_read(task.id)?;
        Ok(task)
    }

    /// If this fails, the next run tries it again.
    ///
    /// The setup in `loaded`, with which the worktree was prepared, runs first. If it does not
    /// succeed, the one that a new task would get now is tried, or else a setup that was corrected
    /// would never run here.
    async fn set_up_again(
        &self,
        store: &mut EventStore,
        task: &Task,
        loaded: &LoadedConfig,
        git: &Arc<TaskGit>,
    ) -> Result<(), Error> {
        let repo = self.main_worktree().await?;
        let history = store.history(task.id)?;
        let preparation = Preparation {
            nook: self.nook,
            task,
            project: self.project,
            repo: &repo,
            config: &loaded.config.worktree,
            earlier: history.placed.as_ref(),
            has_run: true,
            environment: &self.environment,
            logs: &self.logs(task),
            place: Some(self.place()),
        };
        let (now, cancel) = (&self.loaded.config.worktree, self.interruption());
        worktree::set_up_again(self.supervisor, store, preparation, git, now, cancel).await?;
        let note = self.nook.setup_again(self.project, task.id);
        std::fs::remove_file(&note)
            .map_err(|error| Error::failed(format!("could not delete {}", note.display()), error))
    }

    /// In this environment, Git does not push. The setup, the checks, and nook itself do not get
    /// it.
    async fn environment_of_agent(
        &self,
        environment: &Environment,
        task: &Task,
    ) -> Result<Environment, Error> {
        let (environment, worktree) = (environment.clone(), task.worktree.clone());
        let first = self.nook.git_config_of_agent(self.project, task.id);
        spawn_blocking(move || without_push(&environment, &worktree, &first))
            .await
            .expect("reading the remotes does not panic")
    }

    /// The agent of an earlier run may have changed what the worktree points to, so that is
    /// compared with the repository.
    async fn look_before(&self, task: &Task) -> Result<Before, Error> {
        let (id, worktree) = (task.id, task.worktree.clone());
        let (lock, git_dir) = (self.nook.project_lock(self.project), self.git_dir.clone());
        let index = self.nook.task_index(self.project, task.id);
        let heard = if task.state == TaskState::Verifying {
            RefWatch::without_agent()
        } else {
            RefWatch::default()
        };
        with_store(self.stores, self.project, move |store| {
            let mut git = TaskGit::reopen(id, &git_dir, &worktree, index)?;
            git.remember_submodules()?;
            let refs = refs::Snapshot::take(store, id, &lock, &git_dir, &git)?;
            Ok(Before {
                refs: Arc::new(refs),
                merging: git.merge_to_commit()?.map(Arc::new),
                git: Arc::new(git),
                heard,
            })
        })
        .await
    }

    /// Keeps the files, so that `changes` can tell what the agent changes. What it kept before is
    /// dropped.
    async fn watch_changes(
        &self,
        task: &Task,
        base_commit: &str,
        history: &Arc<History>,
        left_out: &LeftOut,
        changes: &changes::Shared,
    ) -> Result<(), Error> {
        let (id, worktree, git_dir) = (task.id, task.worktree.clone(), self.git_dir.clone());
        let index = self.nook.changes_index(self.project, id);
        let objects = self.nook.changes_objects(self.project, id);
        let (base_commit, bases) = (base_commit.to_owned(), history.bases.clone());
        let (left_out, changes) = (left_out.clone(), changes.clone());
        spawn_blocking(move || {
            let shared = || changes.lock().expect("comparing files does not panic");
            // First, because it removes its files, whose place the new ones take.
            drop(shared().take());
            let git = TaskGit::reopen(id, &git_dir, &worktree, index)?;
            let opened = Changes::open(git, base_commit, bases, left_out, objects)?;
            *shared() = Some(opened);
            Ok(())
        })
        .await
        .expect("keeping the files does not panic")
    }

    /// What a conversation left in which the user wrote nothing. `compared` says whether everything
    /// is as it was. A task that was Dropped is dropped again then.
    async fn left(
        &self,
        task: &Task,
        history: &History,
        compared: impl Future<Output = Compared>,
    ) -> Left {
        let compared = compared.await;
        match history.if_untouched() {
            _ if compared == Compared::Changed => Left::Changes,
            Some(stop) if compared == Compared::Untouched => {
                if stop.to != TaskState::Dropped {
                    return Left::Back(Box::new(Ok(stop)));
                }
                match self.hold_unused_terminal(task).await {
                    Ok(unused) => Left::Back(Box::new(self.drop_again(task, stop, &unused).await)),
                    Err(error) => {
                        let error = describe(&error);
                        tracing::info!(task = %task.id, error, "a dropped task stays open");
                        Left::NothingKnown
                    }
                }
            }
            _ => Left::NothingKnown,
        }
    }

    /// Compares the worktree with what `changes` kept, and the refs and settings with those from
    /// `before`.
    async fn compare(
        &self,
        task: &Task,
        changes: &changes::Shared,
        before: &Before,
        expected: Expected,
    ) -> Compared {
        match self.changed_refs(task, before).await {
            Ok(refs) if refs.changes.is_empty() => {}
            Ok(_) => return Compared::Changed,
            Err(_) => return Compared::Unknown,
        }
        let (branch, changes) = (task.branch.clone(), changes.clone());
        let (git, merging) = (before.git.clone(), before.merging.clone());
        let compared = spawn_blocking(move || {
            if git.has_new_merge(&expected, merging.as_deref())? {
                return Ok(Compared::Changed);
            }
            let changes = changes.lock().expect("comparing files does not panic");
            let changes = changes.as_ref();
            changes.map_or(Ok(Compared::Unknown), |changes| changes.compare(&branch))
        })
        .await
        .expect("comparing the worktree does not panic");
        compared.unwrap_or_else(|error| {
            tracing::info!(task = %task.id, error = describe(&error), "could not compare the files");
            Compared::Unknown
        })
    }

    /// A lead can have started or ended the conversation, so each open terminal counts as in use.
    async fn hold_unused_terminal(&self, task: &Task) -> Result<Unused, Error> {
        let (terminals, project, id) = (Arc::clone(self.terminals), self.project.clone(), task.id);
        spawn_blocking(move || terminals.hold_unused(&project, id, StartedBy::Lead))
            .await
            .expect("looking into a terminal does not panic")
    }

    /// `task` goes back to `stop`, as with [`worktree::drop_again`].
    async fn drop_again(
        &self,
        task: &Task,
        stop: StateChanged,
        unused: &Unused,
    ) -> Result<StateChanged, Error> {
        let terminal = unused.shell.clone();
        let (id, git_dir, loaded) = (task.id, self.git_dir.clone(), self.loaded.clone());
        let lock = self.nook.project_lock(self.project);
        let index = self.nook.task_index(self.project, id);
        let (supervisor, project) = (Arc::clone(self.supervisor), self.project.clone());
        let environment = self.environment.clone();
        let logs = self.nook.task_logs(self.project, id);
        let nook = self.nook.clone();
        with_store(self.stores, self.project, move |store| {
            let teardown = Teardown {
                nook: &nook,
                supervisor: &supervisor,
                project: &project,
                config: loaded.config.teardown.clone(),
                environment,
                logs,
                is_empty: AtomicBool::new(false),
                terminal,
            };
            let place = worktree::Place {
                lock: &lock,
                repo: &git_dir,
                index,
                loaded: &loaded,
                teardown,
            };
            worktree::drop_again(store, &place, id, stop)
        })
        .await
    }

    /// Whether the worktree is on its branch and holds exactly `commit`, and no ref or setting
    /// changed since `before`. What cannot be found out counts as a change.
    ///
    /// Without a `commit`, it is the last one of the branch, which has to have the recorded one.
    /// The gates run on it then, so of the refs only what [`refs::stops`] them counts.
    async fn is_unchanged(
        &self,
        task: &Task,
        commit: Option<String>,
        left_out: LeftOut,
        before: &Before,
        expected: Expected,
    ) -> bool {
        let Ok(changed) = self.changed_refs(task, before).await else {
            return false;
        };
        let counts = |change| commit.is_some() || refs::stops(change, task);
        if changed.changes.iter().any(counts) {
            return false;
        }
        let (git, branch) = (before.git.clone(), task.branch.clone());
        let merging = before.merging.clone();
        let made = task.commit.clone().filter(|_| commit.is_none());
        let compared = spawn_blocking(move || {
            git.ensure_on_branch(&branch)?;
            // The files of a merge can be those of the last commit.
            let is_open = commit.is_none() && git.is_merging()?;
            if is_open || git.has_new_merge(&expected, merging.as_deref())? {
                return Err(Error::other("a merge is not committed yet"));
            }
            let commit = commit.map_or_else(|| git.head(), Ok)?;
            // The agent may have been about to make its commits anew.
            let made = made.unwrap_or_else(|| commit.clone());
            if !is_ancestor(git.common_dir(), &made, &commit)? {
                return Err(Error::other(
                    "the branch does not have what was made before",
                ));
            }
            git.ensure_matches(&commit, &left_out)
        })
        .await
        .expect("comparing the worktree does not panic");
        if let Err(error) = &compared {
            tracing::info!(task = %task.id, error = describe(error), "the task changed");
        }
        compared.is_ok()
    }

    async fn commit(
        &self,
        store: &mut EventStore,
        task: &Task,
        base_commit: &str,
        config: &config::Worktree,
        before: &Before,
    ) -> Result<(CommitRecorded, DiffSummary), Error> {
        let diff = self.diff(task);
        let place = Some(self.place());
        let git = &before.git;
        commit::run(store, task, base_commit, config, git, &diff, place.as_ref()).await
    }

    async fn run_checks(
        &self,
        store: &mut EventStore,
        task: &Task,
        checked: Checked<'_>,
        before: &Before,
    ) -> Result<(), Error> {
        let history = store.history(task.id)?;
        let run = CheckRun {
            task,
            project: self.project,
            place: Some(FilesAt {
                in_gates: true,
                ..self.place()
            }),
            config: checked.loaded,
            prepared: history.placed.as_ref(),
            commit: checked.commit,
            git: &before.git,
            settings: before.refs.settings(),
            environment: &self.environment,
            logs: &self.check_logs(task, &history),
            diff: &self.diff(task),
            changes: checked.changes,
            earlier: checked.earlier,
            task_logs: &self.nook.task_logs(self.project, task.id),
            goes_on_from: checked.goes_on_from,
            line: self.line,
        };
        let changed_refs = self.changed_refs(task, before);
        check::run(
            self.supervisor,
            store,
            run,
            changed_refs,
            self.interruption(),
        )
        .await?;
        Ok(())
    }

    async fn changed_refs(&self, task: &Task, before: &Before) -> Result<RefsChanged, Error> {
        let (lock, git_dir) = (self.nook.project_lock(self.project), self.git_dir.clone());
        let (refs, git) = (before.refs.clone(), before.git.clone());
        let (heard, environment) = (before.heard.heard(), self.daemon_environment.clone());
        let (nook, project) = (self.nook.clone(), self.project.clone());
        with_store(self.stores, self.project, move |store| {
            let changes = refs.changes(store, &lock, &git_dir, Some(&git))?;
            let known = Known::read(&nook, &project);
            let (pulled, changes) = pulled::known(&git_dir, &known, changes);
            let has_any = !changes.is_empty();
            let remote = has_any.then(|| pulled::remote(&nook, &project, &git_dir, &environment));
            let mut sorted = refs.sort_out(changes, heard, remote.flatten().as_ref());
            sorted.pulled.extend(pulled);
            sorted.pulled.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(sorted)
        })
        .await
        .inspect_err(|error| {
            tracing::error!(
                task = %task.id,
                error = describe(error),
                "could not compare the refs"
            );
        })
    }

    /// `false` if the user stops the task before the repository is free.
    async fn is_free(&self) -> bool {
        let mut interruption = pin!(self.interruption());
        loop {
            let lock = self.nook.project_lock(self.project);
            // Does not wait for the lock, because nothing can end such a wait.
            let is_locked = spawn_blocking(move || {
                // If this fails, the comparison finds that out too.
                matches!(ProjectLock::try_acquire(&lock), Ok(None))
            });
            if !is_locked.await.expect("looking at a lock does not panic") {
                return true;
            }
            tokio::select! {
                () = interruption.as_mut() => return false,
                () = sleep(POLL) => {}
            }
        }
    }

    fn logs(&self, task: &Task) -> PathBuf {
        task_log::run_dir(&self.nook.task_logs(self.project, task.id), task.runs)
    }

    fn check_logs(&self, task: &Task, history: &History) -> PathBuf {
        history.check_logs(&self.nook.task_logs(self.project, task.id))
    }

    fn diff(&self, task: &Task) -> PathBuf {
        self.nook.task_diff(self.project, task.id)
    }

    fn interruption(&self) -> impl Future<Output = ()> + use<> {
        self.interruption.requested()
    }
}

fn with_given_limits(loaded: &mut LoadedConfig, given: &[GateLimit]) {
    for limit in given {
        let gates = loaded.config.gates.iter_mut();
        for gate in gates.filter(|gate| gate.name == limit.name) {
            gate.timeout = limit.timeout;
        }
    }
}

/// Runs `work` on a thread that may block.
pub(crate) async fn with_store<T: Send + 'static>(
    stores: &Stores,
    project: &ProjectName,
    work: impl FnOnce(&mut EventStore) -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    let (stores, project) = (stores.clone(), project.clone());
    spawn_blocking(move || work(&mut stores.open(&project)?))
        .await
        .expect("reading the store and the refs does not panic")
}
