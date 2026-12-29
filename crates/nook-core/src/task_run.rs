//! Taking an active task through its steps: creating and preparing the
//! worktree, running the agent, committing, and running the checks.
//!
//! [`TaskRun`] holds what all steps need. Each step is a method of its own that
//! takes what it needs from the step before, so a run can also start later than
//! at the first one: a retry goes on in the worktree of the earlier runs, a
//! conversation begins with the agent, and a recheck runs only the checks, on the
//! commit that an earlier run verified.

pub(crate) mod move_branch;
pub(crate) mod plain;
mod solve;
pub(crate) mod take_in;
mod take_in_task;

use std::path::PathBuf;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::task::spawn_blocking;
use tokio::time::sleep;

use self::take_in::TakenIn;
use crate::Error;
use crate::account::Accounts;
use crate::activity::Watch;
use crate::agent::{self, AgentRun, Left, Ran, Ready, Talked};
use crate::bases::is_ancestor;
use crate::by_hand;
use crate::changes::{self, Changes, Compared};
use crate::check::{self, CheckRun, EarlierChecks};
use crate::commit;
use crate::config::{self, LoadedConfig};
use crate::conversation;
use crate::during::{During, Source};
use crate::environment::Environment;
use crate::error::describe;
use crate::event::{
    CommitRecorded, DiffSummary, RecordedEvent, RefsChanged, StateChanged, WorktreeCreated,
};
use crate::exclusive::Line;
use crate::interruption::Interruption;
use crate::limit::GateLimit;
use crate::lock::ProjectLock;
use crate::no_push::without_push;
use crate::operation::{Hooks, RefWatch};
use crate::paths::{NookDir, is_there};
use crate::prepared::made::LeftOut;
use crate::project::ProjectName;
use crate::recheck;
use crate::refs;
use crate::resume;
use crate::retry::{self, Found};
use crate::scheduler::Questions;
use crate::scheduler::conflicts::{LookAfter, Looks};
use crate::start::{Start, Starts, unrecorded};
use crate::stop;
use crate::store::{EventStore, Stores};
use crate::supervisor::Supervisor;
use crate::task::history::History;
use crate::task::{Task, TaskState};
use crate::task_git::TaskGit;
use crate::task_git::sparse::staged::{Expected, Merging};
use crate::task_log;
use crate::terminal::Host;
use crate::transition::Trigger;
use crate::worktree::{self, Preparation, Teardown};

/// How often a run looks whether something else still works in the repository.
const POLL: Duration = Duration::from_millis(50);

/// One run of a task, with the configuration as it was when the run started. A
/// later change of a `nook.toml` does not reach it. The first run and a retry start
/// a task in Preparing, a conversation starts one in Running, and a recheck in
/// Verifying.
#[derive(Debug)]
pub(crate) struct TaskRun<'a> {
    pub(crate) nook: &'a NookDir,
    pub(crate) stores: &'a Stores,
    pub(crate) supervisor: &'a Arc<Supervisor>,
    /// Where the exclusive checks of every project wait for their turn.
    pub(crate) line: &'a Line,
    pub(crate) hooks: &'a Hooks,
    pub(crate) accounts: &'a Accounts,
    /// Tells once the user has interrupted the task.
    pub(crate) interruption: &'a Interruption,
    pub(crate) project: &'a ProjectName,
    pub(crate) git_dir: PathBuf,
    /// The configuration from the default branch and from `~/.nook/nook.toml`.
    pub(crate) loaded: LoadedConfig,
    /// The environment of the daemon, with the `[env]` of the project applied.
    pub(crate) environment: Environment,
    /// The environment of the daemon alone, in which it talks to GitHub.
    pub(crate) daemon_environment: &'a Environment,
    /// Hears that the agent has ended, and of new commits.
    pub(crate) conflicts: &'a Looks,
    /// Says how old the answers of GitHub about the pull requests are.
    pub(crate) questions: &'a Mutex<Questions>,
}

/// What a run of the checks verifies, and what it compares the results with.
#[derive(Debug, Clone, Copy)]
struct Checked<'a> {
    /// The commit to verify.
    commit: &'a str,
    /// What the task changed.
    changes: &'a DiffSummary,
    /// The configuration of the run.
    loaded: &'a LoadedConfig,
    /// The checks that ended before.
    earlier: EarlierChecks<'a>,
    /// The run before, if the checks that finished there keep their results.
    goes_on_from: Option<u32>,
}

impl<'a> Checked<'a> {
    /// All checks of a commit with its changes, after an agent whose run began with `history`.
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

/// What the run of an agent has besides the [`AgentRun`].
#[derive(Debug, Clone, Copy)]
struct Around<'a> {
    history: &'a Arc<History>,
    /// The configuration of the run.
    loaded: &'a LoadedConfig,
    /// The commit that the task branch started at.
    base_commit: &'a str,
    /// Gets what the agent changes, if somebody needs it.
    changes: &'a changes::Shared,
}

/// The repository as it was before the agent of a run started, or before the
/// checks of a recheck.
#[derive(Debug)]
struct Before {
    refs: Arc<refs::Snapshot>,
    git: Arc<TaskGit>,
    /// The merge that an earlier run left in a sparse checkout.
    merging: Option<Arc<Merging>>,
    /// What the agent has said since then about branches and tags.
    heard: RefWatch,
}

impl TaskRun<'_> {
    /// Runs `task` to its end: from its first step if it is Preparing, from the agent
    /// if it is Running, and as a recheck if it is Verifying. If it is interactive, its
    /// agent runs on the terminal of `host`, which is taken then, and `changes` gets
    /// what it changes.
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
            // In a box, because each of those around it would hold a copy, as below.
            return Box::pin(self.recheck(store, task)).await;
        }
        let events = store.events(task.id)?;
        let history = Arc::new(History::read(events.clone()));
        let mut loaded = history.settings(&self.loaded);
        with_given_limits(&mut loaded, &history.limits);
        store.record_config(task.id, (&loaded).into())?;
        let (prompt, if_gone) = self.prompt(task, &history, &events)?;
        let agent = loaded.config.agent(history.agent())?;
        // The settings can have changed since the run was requested.
        task.check_reach(self.project, agent)?;
        // Before a worktree is made and prepared for nothing. It is looked for again just before
        // the agent starts.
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
        // Not only right before the agent starts, because the setup works in the same worktree.
        self.ensure_may_start(store, task).await?;
        // Also if the setup fails, which can have changed something too.
        let look = self.conflicts.look_after(self.project, task.id, &watch);
        let ready = self.make_ready(store, task, &history, &loaded).await;
        // The setup can commit too. Who commits from now on is not from it, also if it failed.
        by_hand::left::note(store, &self.git_dir, task.id).await;
        ready?;
        let run = AgentRun {
            task,
            project: self.project,
            repo: &self.git_dir,
            agent,
            prompt: prompt.as_deref(),
            conversation: history.goes_on_in(),
            if_gone: if_gone.as_deref(),
            anew_because: None,
            environment: &self.environment.of_task(task.id, self.project),
            accounts: self.accounts,
            logs: &self.logs(task),
            hooks: self.hooks,
            // These two are known once the repository was looked at.
            refs: &RefWatch::default(),
            during: None,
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
            let checks = self.verify(store, &task, around, before, (look, &watch));
            Box::pin(checks).await?;
        }
        Ok(())
    }

    /// Runs the agent of `run`, on the terminal of `host` if the user talks to it. Returns the task
    /// as it is then, and what the repository was before the agent. It is `None` if nothing is left
    /// to compare or to do.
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
                        // The agent can work all the same. Nobody knows then what it changed.
                        Err(error) if !talks => {
                            let error = describe(&error);
                            tracing::warn!(task = %task.id, error, "could not keep the files");
                        }
                        kept => kept?,
                    }
                }
                let environment = self.environment_of_agent(own, task).await?;
                // Last, because everything before takes its time, and the agent starts next.
                self.ensure_may_start(&mut self.stores.open(self.project)?, task)
                    .await?;
                Ok((before, environment))
            };
            let cancel = self.interruption();
            let ready = agent::get_ready(self.supervisor, store, &mut run, talks, cancel, look);
            let Some((given, (before, environment))) = ready.await? else {
                return Ok(None);
            };
            let source = self.source(task, &before, base_commit, loaded);
            let gates = &loaded.config.gates;
            let during = During::new(gates, &self.environment, self.stores, self.line, source);
            let ready = Ready {
                run: AgentRun {
                    environment: &environment,
                    refs: &before.heard,
                    during: during.as_ref(),
                    ..run.clone()
                },
                given,
            };
            // The commit that holds everything there is, if it was checked already. An agent that solves
            // a conflict before the gates can have committed that itself.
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
                let left = |others_same| self.left(task, history, compared, others_same);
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
                // The worktree is gone, and with it the settings to compare. It was done before.
                let is_compared = task.state == TaskState::Dropped;
                Ran::Over { task, is_compared }
            } else {
                // Without the comparison, the next agent gets the text again, which does no harm.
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

    /// Fails if the agent of `task` may not start, see [`by_hand::start::ensure_may_start`].
    async fn ensure_may_start(&self, store: &mut EventStore, task: &Task) -> Result<(), Error> {
        // If it fails, the task can be back where it was. Its run ends then without another state.
        let base = self.loaded.base_branch();
        by_hand::start::ensure_may_start(store, &self.git_dir, base, task.id).await
    }

    /// Commits what the agent of the Verifying `task` changed since `base_commit`, takes in another
    /// task that is about to be merged and conflicts, or else the base branch, lets the agent solve a
    /// conflict with that once, and runs the checks. `look` is dropped before anything else runs, and
    /// `watch` watches the agent.
    async fn verify(
        &self,
        store: &mut EventStore,
        task: &Task,
        around: Around<'_>,
        before: Before,
        (look, watch): (LookAfter<'_>, &Watch),
    ) -> Result<(), Error> {
        let Around {
            history,
            loaded,
            base_commit,
            ..
        } = around;
        let own = self.commit(store, task, base_commit, &loaded.config.worktree, &before);
        let own = own.await?;
        let other = self.take_task_in(store, task, loaded, &before, (&own.0, &own.1));
        if let Some(asked) = other.await? {
            drop(look);
            if asked.state != TaskState::Running {
                return Ok(());
            }
            let solved = self.solve_and_check(store, &asked, around, before, watch);
            return Box::pin(solved).await;
        }
        let taken_in = self.take_base_in(store, task, loaded, &before, (&own.0, &own.1));
        let taken_in = taken_in.await?;
        drop(look);
        let now = match taken_in {
            TakenIn::Nothing => None,
            TakenIn::Merged(recorded, changes) => Some((recorded, changes)),
            TakenIn::Conflict(conflict) => {
                // The next agent is compared with what is there when it starts, so what changed since
                // the last comparison would be lost.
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

    /// Lets the agent of the Running `task`, which is asked for that, solve a conflict, and runs the
    /// checks then. `before` is what the repository was before the last agent.
    async fn solve_and_check(
        &self,
        store: &mut EventStore,
        task: &Task,
        around: Around<'_>,
        before: Before,
        watch: &Watch,
    ) -> Result<(), Error> {
        // The agent can wait for hours until it starts. What a person changes meanwhile would be taken
        // for a change by the task if the daemon stopped.
        store.forget_refs_read(task.id)?;
        drop(before);
        let Some(solved) = self.solve(store, task, around, watch).await? else {
            return Ok(());
        };
        let checked = Checked::after(&solved.commit, around.loaded, &solved.history);
        // Nothing is taken in a second time, however far the base branch has moved.
        self.run_checks(store, &solved.task, checked, &solved.before)
            .await
    }

    /// What the gates before the end of the agent of `task` get their diff from.
    fn source<'b>(
        &self,
        task: &Task,
        before: &'b Before,
        base_commit: &'b str,
        loaded: &'b LoadedConfig,
    ) -> Source<'b> {
        Source {
            git: &before.git,
            settings: before.refs.settings(),
            base_commit,
            config: &loaded.config.worktree,
            dir: self.nook.during(self.project, task.id, task.runs),
        }
    }

    /// Prepares the worktree of `task`, or sets it up again if an earlier run has prepared it.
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

    /// What the agent of `task` is told in the run that `events` end in, or `None` if the user
    /// says it on the terminal. The second is what it is told in a new conversation if the one in
    /// which it goes on is gone, or `None` if the user decides then.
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
                let if_gone = (!history.asks_if_gone()).then_some(opening.starts_anew);
                (Some(opening.goes_on), if_gone)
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

    /// Runs the checks again on the commit that the last run verified, as the
    /// next run of the Verifying `task`, or as the same one if an earlier daemon stopped during
    /// its checks. The worktree was prepared with the settings of the first run, so they are kept
    /// and the rest is read again. If the user gave the checks that did not finish more time, only
    /// those run.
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
        // As before an agent starts. A run whose checks begin again can be in a stopped project.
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
                self.conflicts.look_at(self.project);
                history = store.history(task.id)?;
            }
        } else if history.taken.is_some() {
            let config = &loaded.config.worktree;
            let start = history.base_commit.as_deref().unwrap_or_default();
            self.commit(store, task, start, config, &before).await?;
            self.conflicts.look_at(self.project);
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

    /// Finds the worktree of an earlier run, or creates it: from the branch if the
    /// task was dropped, and together with the branch if there is none. Returns the
    /// commit that the branch started at, or `None` if the task waits again because the
    /// changes that it needs conflict.
    async fn open_worktree(&self, task: &Task) -> Result<Option<String>, Error> {
        let lock = self.nook.project_lock(self.project);
        let index = self.nook.task_index(self.project, task.id);
        let (git_dir, base) = (self.git_dir.clone(), self.loaded.base_branch().to_owned());
        let (task, environment) = (task.clone(), self.daemon_environment.clone());
        with_store(self.stores, self.project, move |store| {
            // Nothing is found in the first run.
            let (history, found) = {
                let _lock = ProjectLock::acquire(&lock)?;
                let history = unrecorded::complete(store, &git_dir, &task)?;
                let found = history.find_worktree(&git_dir, &task, index)?;
                (history, found)
            };
            let base_commit = match found {
                Found::Worktree { base_commit } => {
                    if history.has_recorded_worktree() {
                        return Ok(Some(base_commit));
                    }
                    // The daemon was killed between restoring the worktree and recording that.
                    // Without a record, nobody knows later that the worktree is the task's.
                    base_commit
                }
                Found::Branch { base_commit } => {
                    worktree::restore(&lock, &git_dir, &task)?;
                    base_commit
                }
                Found::Nothing => {
                    let starts = Starts {
                        repo: &git_dir,
                        base: &base,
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
                    unrecorded::create(store, &lock, &git_dir, &task, built_on)?;
                    return Ok(Some(start));
                }
            };
            let created = WorktreeCreated {
                base_commit: base_commit.clone(),
                contains: history.contains,
                from_github: None,
            };
            store.record_worktree_created(task.id, created)?;
            Ok(Some(base_commit))
        })
        .await
    }

    /// The working tree of the user, which the files for the worktree of a task come from.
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
        };
        worktree::prepare(self.supervisor, store, preparation, self.interruption()).await?;
        // The setup has just run. Usually there is no note.
        let _ = std::fs::remove_file(self.nook.setup_again(self.project, task.id));
        Ok(())
    }

    /// Whether the setup of `task` has to run again, because Nook has removed output since that it
    /// may have made. Waits then until the project is not stopped.
    async fn has_to_set_up(&self, store: &mut EventStore, task: &Task) -> Result<bool, Error> {
        if !is_there(&self.nook.setup_again(self.project, task.id))? {
            return Ok(false);
        }
        let cancel = pin!(self.interruption());
        stop::wait_until_started(self.supervisor, store, "the setup", cancel).await?;
        Ok(true)
    }

    /// Runs the setup of the Verifying `task` again. It can run what the agent wrote, so what it
    /// changes in the repository is recorded like what the checks change. Returns the task, which
    /// is an Error if that stops it.
    ///
    /// That is done before the checks wait for the start of their project, because what a person
    /// changes meanwhile is not from the task.
    async fn set_up_to_check(
        &self,
        store: &mut EventStore,
        task: &Task,
        loaded: &LoadedConfig,
    ) -> Result<Task, Error> {
        let before = self.look_before(task).await?;
        let set_up = self.set_up_again(store, task, loaded, &before.git).await;
        by_hand::left::note(store, &self.git_dir, task.id).await;
        let changed = self.changed_refs(task, &before).await;
        if let Err(error) = set_up {
            // Why it failed is the reason of the task, and whatever changed is next to that.
            if let Ok(changed) = changed {
                refs::note(store, task.id, changed)?;
            }
            return Err(error);
        }
        let task = refs::record(store, task.clone(), changed?)?;
        store.forget_refs_read(task.id)?;
        Ok(task)
    }

    /// Runs the setup of `task` again in its worktree, which is that of `git`. If this fails, the
    /// next run tries it again.
    ///
    /// `loaded` has the settings that the worktree was prepared with, and its setup is the one
    /// that runs. Only if it does not succeed, the one that a new task would get now is tried, or
    /// else a setup that was corrected would never run here.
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
        };
        let (now, cancel) = (&self.loaded.config.worktree, self.interruption());
        worktree::set_up_again(self.supervisor, store, preparation, git, now, cancel).await?;
        let note = self.nook.setup_again(self.project, task.id);
        std::fs::remove_file(&note)
            .map_err(|error| Error::failed(format!("could not delete {}", note.display()), error))
    }

    /// `environment` for the agent of `task`, in which Git does not push. The setup, the checks, and
    /// Nook itself do not get it.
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

    /// The agent of an earlier run may have changed what the worktree points to, so
    /// that is compared with the repository.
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

    /// Keeps the files of the worktree as they are before the agent starts, so that
    /// `changes` can tell what it changes. What it kept before is dropped.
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

    /// What a conversation about `task` left, in which the user wrote nothing. `compared` says
    /// whether everything is as it was. A task that was Dropped is dropped again then.
    ///
    /// `are_others_same` says whether the clones of other projects are too. If not, or if that is not
    /// known, that can be the work of a person, who wants the task to stay where it was. The change is
    /// recorded, and the next checks have it. But a task that is Passed, or that a person can approve
    /// as it is, gets there without other checks, and nobody would see it. So it is checked again at
    /// once, however the conversation ended, and whether or not its own files could be compared.
    async fn left(
        &self,
        task: &Task,
        history: &History,
        compared: impl Future<Output = Compared>,
        are_others_same: bool,
    ) -> Left {
        let compared = compared.await;
        let shows_it = |state| !matches!(state, TaskState::Passed | TaskState::NeedsReview);
        match history.if_untouched() {
            _ if compared == Compared::Changed => Left::Changes,
            Some(stop) if !are_others_same && !shows_it(stop.to) => Left::ToCheck {
                nothing_happened: compared == Compared::Untouched,
            },
            Some(stop) if compared == Compared::Untouched => {
                Left::Back(Box::new(if stop.to == TaskState::Dropped {
                    self.drop_again(task, stop).await
                } else {
                    Ok(stop)
                }))
            }
            _ => Left::NothingKnown,
        }
    }

    /// Whether the agent of `task` left everything as it was: the worktree is as
    /// `changes` kept it, and no ref or setting of the repository changed since `before`.
    async fn compare(
        &self,
        task: &Task,
        changes: &changes::Shared,
        before: &Before,
        expected: Expected,
    ) -> Compared {
        // Logged there if it fails.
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

    /// Removes the worktree of `task`, which goes back to `stop`, as
    /// [`worktree::drop_again`] does.
    async fn drop_again(&self, task: &Task, stop: StateChanged) -> Result<StateChanged, Error> {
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
                // This is part of a run, during which nobody measures the worktree.
                begins: &|| {},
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

    /// Whether the worktree of `task` is on its branch and holds exactly `commit`, and no ref or
    /// setting of the repository changed since `before`. What cannot be found out counts as a change.
    ///
    /// Without a `commit`, it is the last one of the branch, which has to have the recorded one. The
    /// gates run on it then, so of the refs only what [`refs::stops`] them counts.
    async fn is_unchanged(
        &self,
        task: &Task,
        commit: Option<String>,
        left_out: LeftOut,
        before: &Before,
        expected: Expected,
    ) -> bool {
        // Logged there if it fails.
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
            // An agent that failed can have been about to make its commits anew.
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

    /// Commits what the agent of the Verifying `task` left. `base_commit` is
    /// where the task branch started.
    async fn commit(
        &self,
        store: &mut EventStore,
        task: &Task,
        base_commit: &str,
        config: &config::Worktree,
        before: &Before,
    ) -> Result<(CommitRecorded, DiffSummary), Error> {
        let diff = self.diff(task);
        let ends = (&**self.supervisor, self.interruption());
        commit::run(ends, store, task, base_commit, config, &before.git, &diff).await
    }

    /// Runs every check on `checked.commit`, which the worktree of the Verifying
    /// `task` has to hold, and records the verdict.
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
        with_store(self.stores, self.project, move |store| {
            let changes = refs.changes(store, &lock, &git_dir, Some(&git))?;
            Ok(refs.sort_out(changes, heard, &git_dir, &environment))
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

    /// Waits until nothing else works in the repository, and returns `true` then. It is `false` if
    /// the user stops the task before that, because they do not wait for other work.
    async fn is_free(&self) -> bool {
        let mut interruption = pin!(self.interruption());
        loop {
            let lock = self.nook.project_lock(self.project);
            // It does not wait for the lock, because nothing can end such a wait. It would go on
            // after the end of the task, and take the lock at some time.
            let is_locked = spawn_blocking(move || {
                // If this fails, the comparison finds that out too, and says so.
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

    /// The log directory of the last run of `task`.
    fn logs(&self, task: &Task) -> PathBuf {
        task_log::run_dir(&self.nook.task_logs(self.project, task.id), task.runs)
    }

    /// The log directory of the checks that `task`, which has this `history`, runs now.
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

/// Gives each gate of `loaded` its limit in `given`, if the user gave it one.
fn with_given_limits(loaded: &mut LoadedConfig, given: &[GateLimit]) {
    for limit in given {
        let gates = loaded.config.gates.iter_mut();
        for gate in gates.filter(|gate| gate.name == limit.name) {
            gate.timeout = limit.timeout;
        }
    }
}

/// Runs `work` with the store of `project` where it may block.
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
