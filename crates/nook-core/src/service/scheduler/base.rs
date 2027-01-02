//! The base branch on GitHub: asking for it before a task starts, and moving the branch here to it.
//!
//! GitHub is asked before any lock is taken, and the runs that start at the same time share one
//! question. What it answers is [kept](github_base), and the settings and the start of every run
//! are read from there.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use nook_protocol::base::{BaseRefusal, BaseStatus, BaseUpdated, Unfinished, WhyNotUpdated};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

use super::Scheduler;
use crate::Error;
use crate::records::config::load_project;
use crate::records::gates::Heard;
use crate::records::github_base::{self, Known};
use crate::records::pull_request::{FETCH_TIMEOUT, PullRequestStatus, fetch_base};
use crate::repository::branch::{commit_at, resolve_branch};
use crate::repository::project::{ProjectName, Registry};
use crate::repository::remote::Remote;
use crate::run::refs::pulled;
use crate::run::start::base::Asked;
use crate::run::update_base::{self, Earlier, Update};
use crate::system::error::describe;

/// A run waits no longer for GitHub. The question goes on for the next one.
const LIMIT: Duration = Duration::from_secs(10);

/// How often nook looks whether a person has moved the branch. That reads a few files.
const LOOKS: Duration = Duration::from_secs(2);

/// How often a new daemon looks whether Git of an update has ended that an earlier one began.
const LOOKS_FOR_GIT: Duration = Duration::from_millis(500);

#[derive(Debug, Clone)]
pub(super) enum Answer {
    /// What GitHub has is [kept](github_base).
    Kept,
    NotOnGitHub,
    /// Nobody was asked, because it [can be somebody else](github_base::whom_to_ask) by now.
    WhomChanged,
    /// Why there is none.
    None(String),
}

/// `None` until GitHub has answered.
pub(super) type Question = watch::Receiver<Option<Answer>>;

impl Scheduler {
    /// Before a run reads its settings. With `take_in_base = false`, nobody is asked.
    pub(super) async fn ask_before_a_run(&self, project: &ProjectName) -> Asked {
        let takes_in = { self.config_of(project).await }.is_some_and(|it| it.take_in_base);
        if !takes_in {
            return Asked::No;
        }
        self.ask_github(project).await
    }

    /// Takes no longer than [`LIMIT`].
    pub(super) async fn ask_github(&self, project: &ProjectName) -> Asked {
        let mut question = self.ask_for_base(project);
        let answer = timeout(LIMIT, question.wait_for(Option::is_some)).await;
        match answer.ok().and_then(Result::ok).and_then(|it| it.clone()) {
            Some(Answer::Kept) => Asked::Answered,
            Some(Answer::NotOnGitHub) => Asked::NotOnGitHub,
            Some(Answer::WhomChanged | Answer::None(_)) | None => Asked::NoAnswer,
        }
    }

    /// Joins a question that GitHub has not answered yet.
    fn ask_for_base(&self, project: &ProjectName) -> Question {
        let mut asking = self.asking();
        if let Some(question) = asking.get(project) {
            return question.clone();
        }
        let (tell, question) = watch::channel(None);
        asking.insert(project.clone(), question.clone());
        let (this, name) = (self.clone(), project.clone());
        tokio::spawn(async move {
            let of = name.clone();
            let answer = this.blocking(move |this| this.ask_for_base_now(&of)).await;
            let answer = answer.unwrap_or_else(|error| {
                let error = describe(&error);
                tracing::warn!(project = %name, error, "could not ask GitHub about the base branch");
                Answer::None(error)
            });
            this.asking().remove(&name);
            tell.send_replace(Some(answer));
            this.0.base_changed.send_replace(());
        });
        question
    }

    fn ask_for_base_now(&self, project: &ProjectName) -> Result<Answer, Error> {
        let nook = &self.0.nook;
        let mut asked: Vec<String> = Vec::new();
        loop {
            // With an answer, the `nook.toml` of GitHub counts, which can name another base branch.
            let (registered, loaded) = load_project(nook, project)?;
            let mut branches = vec![loaded.branch.as_str(), loaded.base_branch()];
            branches.dedup();
            branches.retain(|branch| !asked.iter().any(|asked| asked == branch));
            if branches.is_empty() {
                return Ok(Answer::Kept);
            }
            let (repo, environment) = (&registered.git_dir, &self.0.environment);
            let Some(remote) = github_base::whom_to_ask(nook, project, repo, environment)? else {
                return Ok(Answer::WhomChanged);
            };
            if !remote.is_github() {
                return Ok(Answer::NotOnGitHub);
            }
            let at = SystemTime::now();
            let newest = pulled::newest_of(&remote, &branches)?;
            for branch in &branches {
                if !newest.contains_key(*branch) {
                    github_base::forget(nook, project, branch)?;
                }
            }
            github_base::heard(nook, project, &remote.origin, &newest, at)?;
            asked.extend(branches.into_iter().map(str::to_owned));
        }
    }

    /// GitHub, asked `at` that time, named the last commit of the base of a pull request in the
    /// `repository`. After a merge, that is the one that the next task starts from, also if GitHub
    /// is silent then.
    pub(super) fn try_hear_base(
        &self,
        project: &ProjectName,
        repository: &str,
        status: &PullRequestStatus,
        at: SystemTime,
    ) {
        if let Err(error) = self.hear_base(project, repository, status, at) {
            let error = describe(&error);
            tracing::warn!(%project, error, "could not get the base branch from GitHub");
        }
    }

    fn hear_base(
        &self,
        project: &ProjectName,
        repository: &str,
        status: &PullRequestStatus,
        at: SystemTime,
    ) -> Result<(), Error> {
        let nook = &self.0.nook;
        let (branch, Some(commit)) = (status.base.as_git(), &status.base_commit) else {
            return Ok(());
        };
        let (registered, loaded) = load_project(nook, project)?;
        let is_wanted = [loaded.branch.as_str(), loaded.base_branch()].contains(&branch);
        if !is_wanted || !loaded.config.take_in_base {
            return Ok(());
        }
        let (repo, environment) = (&registered.git_dir, &self.0.environment);
        let remote = github_base::whom_to_ask(nook, project, repo, environment)?;
        // The pull request can be in another repository than the one that the tasks start from.
        let is_there = |remote: &Remote<'_>| {
            let origin = remote.origin.on_github();
            origin.is_some_and(|origin| origin.eq_ignore_ascii_case(repository))
        };
        let Some(remote) = remote.filter(is_there) else {
            return Ok(());
        };
        fetch_base(FETCH_TIMEOUT, repo, environment, commit)?;
        let named = BTreeMap::from([(branch.to_owned(), commit.clone())]);
        github_base::heard(nook, project, &remote.origin, &named, at)?;
        self.0.base_changed.send_replace(());
        Ok(())
    }

    /// Nobody is asked for this. `None` if the settings or the branch cannot be read.
    pub(crate) async fn base_status(&self, project: &ProjectName) -> Option<BaseStatus> {
        let name = project.clone();
        let read = self.blocking(move |this| this.read_base_status(&name));
        read.await
            .inspect_err(|error| {
                let error = describe(error);
                tracing::debug!(%project, error, "could not read the base branch");
            })
            .ok()
    }

    fn read_base_status(&self, project: &ProjectName) -> Result<BaseStatus, Error> {
        let nook = &self.0.nook;
        let (registered, loaded) = load_project(nook, project)?;
        let (repo, branch) = (&registered.git_dir, loaded.base_branch());
        let here = commit_at(repo, branch)?.ok_or_else(|| Error::BranchNotFound {
            branch: branch.to_owned(),
        })?;
        let on_github = if loaded.config.take_in_base {
            Known::read(nook, project).on_github(repo, branch, &here)?
        } else {
            None
        };
        Ok(BaseStatus {
            branch: branch.to_owned(),
            here,
            on_github,
            settings: loaded.settings_from,
            unfinished: self.read_unfinished(project)?,
        })
    }

    /// While an update runs, its files are not as before, and that is no news.
    fn read_unfinished(&self, project: &ProjectName) -> Result<Option<Unfinished>, Error> {
        let turn = self.turn_to_update(project);
        let Ok(_turn) = turn.try_lock() else {
            return Ok(None);
        };
        update_base::left(&self.0.nook.base_update(project))
    }

    fn turn_to_update(&self, project: &ProjectName) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(self.updating().entry(project.clone()).or_default())
    }

    /// Of an update that the daemon before this one could not finish.
    pub(crate) async fn finish_updates(self) {
        let projects = Registry::load(&self.0.nook).unwrap_or_else(|error| {
            tracing::error!(error = describe(&error), "could not read the projects");
            Registry::default()
        });
        let mut finishing = JoinSet::new();
        for project in projects.projects() {
            let (this, name) = (self.clone(), project.name);
            finishing.spawn(async move {
                loop {
                    match this.finish_update(&name).await {
                        Ok(Earlier::StillRuns) => sleep(LOOKS_FOR_GIT).await,
                        Ok(_) => break,
                        Err(error) => {
                            let error = describe(&error);
                            tracing::error!(project = %name, error, "could not finish an update");
                            break;
                        }
                    }
                }
            });
        }
        finishing.join_all().await;
    }

    async fn finish_update(&self, project: &ProjectName) -> Result<Earlier, Error> {
        let turn = self.turn_to_update(project);
        let _turn = turn.lock().await;
        let dir = self.0.nook.base_update(project);
        let finished = self.blocking(move |this| update_base::finish(&dir, &this.0.environment));
        finished.await
    }

    /// Ends once the status is another one than `last`. Nobody tells nook of a `git pull`.
    pub(crate) async fn until_base_moves(&self, project: &ProjectName, last: Option<&BaseStatus>) {
        loop {
            sleep(LOOKS).await;
            if self.base_status(project).await.as_ref() != last {
                return;
            }
        }
    }

    pub(crate) fn base_changes(&self) -> watch::Receiver<()> {
        self.0.base_changed.subscribe()
    }

    /// Moves the base branch here to what GitHub has now, or changes nothing at all.
    pub async fn update_base(
        &self,
        project: ProjectName,
    ) -> Result<Result<BaseUpdated, BaseRefusal>, Error> {
        let name = project.clone();
        let loaded = self.blocking(move |this| load_project(&this.0.nook, &name));
        let (_, loaded) = loaded.await?;
        let branch = loaded.base_branch().to_owned();
        // This needs no GitHub.
        if let Some(why) = self.finish_update(&project).await?.why() {
            return Ok(Err(BaseRefusal { branch, why }));
        }
        let mut question = self.ask_for_base(&project);
        let answer = question.wait_for(Option::is_some).await;
        let answer = answer.map_err(|_| Error::daemon_stopping())?.clone();
        let why = match answer {
            Some(Answer::Kept) => {
                let turn = self.turn_to_update(&project);
                // Only another update of the same branch waits for it.
                let _turn = turn.lock().await;
                let moved = self.blocking(move |this| this.move_base(&project, &branch));
                return moved.await;
            }
            Some(Answer::NotOnGitHub) => WhyNotUpdated::NotOnGitHub,
            Some(Answer::WhomChanged) => {
                self.stop_for(&project, Heard::NoAnswer).await?;
                WhyNotUpdated::WhomNookAsks
            }
            Some(Answer::None(detail)) => WhyNotUpdated::NoAnswer { detail },
            None => unreachable!("it has waited for an answer"),
        };
        Ok(Err(BaseRefusal { branch, why }))
    }

    /// The caller has the turn. The update makes sure that nothing of the person is lost, so this needs no
    /// other lock.
    fn move_base(
        &self,
        project: &ProjectName,
        branch: &str,
    ) -> Result<Result<BaseUpdated, BaseRefusal>, Error> {
        let nook = &self.0.nook;
        let (registered, _) = load_project(nook, project)?;
        let repo = &registered.git_dir;
        let from = resolve_branch(repo, branch)?;
        // The branch moves only to a commit that is kept as named by GitHub, so this is no change
        // for a task that runs.
        let on_github = Known::read(nook, project).on_github(repo, branch, &from)?;
        let refuse = |why| {
            let branch = branch.to_owned();
            Ok(Err(BaseRefusal { branch, why }))
        };
        let Some(on_github) = on_github else {
            return refuse(WhyNotUpdated::NoBranch);
        };
        if on_github.ahead > 0 {
            let count = on_github.ahead;
            return refuse(WhyNotUpdated::OwnCommits { count });
        }
        let to = on_github.commit;
        if on_github.behind > 0 {
            let tasks = self.open_store(project)?.tasks()?;
            let update = Update {
                repo,
                tasks: &tasks,
                environment: &self.0.environment,
                dir: &nook.base_update(project),
                room: self.0.supervisor.room(),
                limit: update_base::LIMIT,
            };
            if let Some(why) = update_base::move_to(update, branch, &to)? {
                return refuse(why);
            }
            tracing::info!(%project, branch, from, to, "updated the base branch");
            self.0.base_changed.send_replace(());
        }
        Ok(Ok(BaseUpdated {
            branch: branch.to_owned(),
            from,
            to,
            commits: on_github.behind,
        }))
    }
}

#[cfg(test)]
pub(super) mod fixture;

#[cfg(test)]
mod tests;
