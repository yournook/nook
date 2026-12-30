//! What refuses a retry or a resume by a person of a task that has ended. The task is only recorded,
//! and its worktree is there.

use std::thread;

use super::*;
use crate::project::ProjectName;
use crate::prompt::LONGEST_TEXT;
use crate::reach::event::samples::sample_reach;
use crate::worktree::event::WorktreeCreated;

const ACCOUNT: &str = "[[account]]\nid = \"0000000a\"\nkind = \"claude-code\"\nname = \"work\"\n";

/// The agent `other` can work, but Nook does not know how it would read other projects.
const SETTINGS: &str = "[pull_request]\nauto = false\n\
     [[agent]]\nname = \"fake\"\nkind = \"claude-code\"\ncommand = \"true\"\n\
     args = [\"{prompt}\"]\ninteractive_args = [\"{prompt}\"]\n\
     [[agent]]\nname = \"other\"\ncommand = \"true\"\nargs = [\"{prompt}\"]\n";

/// The text that each task was created with.
const FIRST: &str = "a prompt";

/// What a person asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asks {
    Retry,
    Resume,
    ResumeOrRetry,
}

const ALL: &[Asks] = &[Asks::Retry, Asks::Resume, Asks::ResumeOrRetry];

/// What is wrong.
#[derive(Debug, Clone, Copy)]
enum Broken {
    Nothing,
    /// The first text in the settings of the project is the second one.
    Settings(&'static str, &'static str),
    OldGit,
    /// The file with the accounts has this text.
    Accounts(&'static str),
    AnotherBranch,
    BranchGone,
    WorktreeGone,
    RecordGone,
    RecordUnreadable,
    /// The last one, because nothing is right after it.
    Closed,
}

/// A task that has ended.
struct Ended {
    app: App,
    id: TaskId,
}

impl Ended {
    fn new() -> Self {
        let app = App::with_account();
        let id = app.record_ended();
        Self { app, id }
    }

    fn set(&self, broken: Broken, is_broken: bool) {
        let app = &self.app;
        let or_right = |wrong: &str, right: &str| if is_broken { wrong } else { right }.to_owned();
        let id = self.id;
        let Task {
            branch, worktree, ..
        } = app.task(id);
        let branch = format!("refs/heads/{branch}");
        let git = |args: &[&str]| {
            app.repo
                .git(&[&["-C", worktree.to_str().unwrap()], args].concat());
        };
        let record = app.record_of_recorded(id);
        match broken {
            Broken::AnotherBranch => {
                git(&["symbolic-ref", "HEAD", &or_right("refs/heads/x", &branch)]);
            }
            Broken::BranchGone if is_broken => git(&["update-ref", "-d", &branch]),
            Broken::BranchGone => git(&["update-ref", &branch, &app.repo.head()]),
            Broken::WorktreeGone => {
                let away = worktree.with_extension("away");
                let (from, to) = if is_broken {
                    (&worktree, &away)
                } else {
                    (&away, &worktree)
                };
                fs::rename(from, to).unwrap();
            }
            Broken::RecordGone if is_broken => fs::remove_file(record).unwrap(),
            Broken::RecordUnreadable if is_broken => {
                fs::remove_file(&record).unwrap();
                // An error for everyone, also for root.
                symlink(&record, &record).unwrap();
            }
            Broken::RecordGone | Broken::RecordUnreadable => {
                // There is none anymore, or only the link.
                let _ = fs::remove_file(&record);
                fs::write(record, "{\"type\":\"user\"}\n").unwrap();
            }
            _ => {}
        }
        match broken {
            Broken::Settings(from, to) => {
                assert!(SETTINGS.contains(from), "{from}");
                let wrong = SETTINGS.replacen(from, to, 1);
                app.repo.write_nook_toml(&or_right(&wrong, SETTINGS));
                app.repo.commit("other settings");
            }
            Broken::Accounts(wrong) => {
                fs::write(app.nook.accounts_file(), or_right(wrong, ACCOUNT)).unwrap();
            }
            Broken::OldGit => {
                let bin = app.home.path().join("bin");
                fs::create_dir_all(&bin).unwrap();
                put_old_git(&bin);
                let env = format!("[env]\nPATH = \"{}:/usr/bin:/bin\"\n", bin.display());
                fs::write(app.nook.config_file(), or_right(&env, "")).unwrap();
            }
            Broken::Closed => drop(app.scheduler.close()),
            _ => {}
        }
    }

    /// Checks that `asks` is refused, and that nothing changed. Returns why.
    async fn why_refused(&self, asks: Asks, prompt: Option<&str>, agent: Option<&str>) -> String {
        let events = || self.app.open_store().events(self.id).unwrap();
        let before = events();
        let refused = self.app.ask(self.id, asks, prompt, agent).await;
        let refused = refused.expect_err("it is refused").to_string();
        assert_eq!(events(), before, "{asks:?}: {refused}");
        refused
    }
}

impl App {
    /// With the [`SETTINGS`] and the [`ACCOUNT`].
    fn with_account() -> Self {
        let app = Self::new(SETTINGS);
        let id = AccountId::try_from("0000000a".to_owned()).unwrap();
        fs::create_dir_all(app.nook.account_home(id)).unwrap();
        fs::write(app.nook.accounts_file(), ACCOUNT).unwrap();
        app
    }

    fn record_of_recorded(&self, id: TaskId) -> PathBuf {
        self.home.path().join(format!("record-{id}.jsonl"))
    }

    /// A task whose agent failed in a conversation, and which reads other projects.
    fn record_ended(&self) -> TaskId {
        let mut store = self.open_store();
        let task = store.create_task(|id| TaskCreated {
            worktree: self
                .nook
                .worktrees(&self.project)
                .join(format!("nook-{id}")),
            prompt: Some(FIRST.to_owned()),
            reach: Some(sample_reach()),
            ..created(&format!("nook/{id}"))
        });
        let task = task.unwrap();
        let id = task.id;
        let worktree = task.worktree.to_str().unwrap();
        self.repo
            .git(&["worktree", "add", "-q", "-b", &task.branch, worktree]);
        let record = self.record_of_recorded(id);
        fs::write(&record, "{\"type\":\"user\"}\n").unwrap();
        let (_, loaded) = load_project(&self.nook, &self.project).unwrap();
        let used = AccountUsed {
            id: AccountId::try_from("0000000a".to_owned()).unwrap(),
            name: "work".parse().unwrap(),
        };
        let step = |from, trigger| {
            Event::StateChanged(StateChanged::new(from, trigger, "test".to_owned()).unwrap())
        };
        for event in [
            Event::ConfigRecorded((&loaded).into()),
            Event::WorktreeCreated(WorktreeCreated {
                base_commit: self.repo.head(),
                contains: Vec::new(),
                from_github: None,
            }),
            step(TaskState::Preparing, Trigger::PreparationSucceeded),
            Event::AccountTaken(AccountTaken {
                account: Some(used),
            }),
            Event::SessionReported(SessionReported {
                session: "0a218508-f669-482b-ad25-ea58910aeb76".to_owned(),
                transcript: Some(record),
            }),
            step(TaskState::Running, Trigger::AgentFailed),
        ] {
            match event {
                Event::StateChanged(change) => drop(store.change_state(id, change).unwrap()),
                event => store.record(id, event).unwrap(),
            }
        }
        id
    }

    async fn ask(
        &self,
        id: TaskId,
        asks: Asks,
        prompt: Option<&str>,
        agent: Option<&str>,
    ) -> Result<Task, crate::Error> {
        let project = self.project.clone();
        ask(&self.scheduler, project, id, asks, (prompt, agent)).await
    }
}

async fn ask(
    scheduler: &Scheduler,
    project: ProjectName,
    id: TaskId,
    asks: Asks,
    (prompt, agent): (Option<&str>, Option<&str>),
) -> Result<Task, crate::Error> {
    let (prompt, agent) = (prompt.map(str::to_owned), agent.map(str::to_owned));
    match asks {
        Asks::Retry => scheduler.retry(project, id, prompt, agent).await,
        Asks::Resume => scheduler.resume(project, id, prompt, false).await,
        Asks::ResumeOrRetry => scheduler.resume(project, id, prompt, true).await,
    }
}

/// What a retry and a resume refuse: what is wrong, what the person asks for with which prompt
/// and agent, and what the refusal says.
type Refusal = (
    Broken,
    &'static [Asks],
    (Option<String>, Option<&'static str>),
    &'static str,
);

fn refusals() -> Vec<Refusal> {
    use Asks::{Resume, ResumeOrRetry, Retry};
    use Broken::{
        Accounts, AnotherBranch, BranchGone, Closed, Nothing, OldGit, RecordGone, RecordUnreadable,
        Settings, WorktreeGone,
    };
    let kind = "kind = \"claude-code\"\n";
    let nothing = || (None, None);
    let cannot_read = "cannot be given the repositories of other projects";
    vec![
        (Nothing, &[Retry], (None, Some("nobody")), "nobody"),
        (Nothing, &[Retry], (None, Some("other")), cannot_read),
        (
            Nothing,
            ALL,
            (Some(" \n".to_owned()), None),
            "the prompt is empty",
        ),
        (
            Nothing,
            ALL,
            (Some("x".repeat(LONGEST_TEXT)), None),
            "too long",
        ),
        (
            Settings("name = \"fake\"", "name = \"new\""),
            ALL,
            nothing(),
            "fake",
        ),
        (
            Settings(kind, ""),
            &[Retry, ResumeOrRetry],
            nothing(),
            cannot_read,
        ),
        (Settings(kind, ""), &[Resume], nothing(), "has no `kind`"),
        (
            Settings(kind, "kind = \"codex\"\n"),
            &[Resume],
            nothing(),
            "another `kind`",
        ),
        (
            Settings("[pull_request]", "[pull_request"),
            ALL,
            nothing(),
            "nook.toml",
        ),
        (OldGit, ALL, nothing(), TOO_OLD),
        (
            Accounts("account = 7"),
            &[Resume, ResumeOrRetry],
            nothing(),
            "accounts.toml",
        ),
        (Accounts(""), &[Resume], nothing(), "account"),
        (AnotherBranch, ALL, nothing(), "branch"),
        (BranchGone, ALL, nothing(), "nook/1"),
        (WorktreeGone, ALL, nothing(), "nook-1"),
        (RecordGone, &[Resume], nothing(), "is gone"),
        (
            RecordUnreadable,
            &[Resume, ResumeOrRetry],
            nothing(),
            "cannot be read",
        ),
        (Closed, ALL, nothing(), "the daemon is stopping"),
    ]
}

#[tokio::test]
async fn a_retry_and_a_resume_are_refused_without_a_change_and_say_why() {
    let ended = Ended::new();
    for (broken, all_asks, (prompt, agent), says) in refusals() {
        ended.set(broken, true);
        for &asks in all_asks {
            let why = ended.why_refused(asks, prompt.as_deref(), agent).await;
            assert!(why.contains(says), "{broken:?} {asks:?}: {why}");
        }
        ended.set(broken, false);
    }
}

/// So that nothing else was the reason in the list above.
#[tokio::test]
async fn without_a_reason_nothing_is_refused() {
    for &asks in ALL {
        let Ended { app, id } = Ended::new();
        let ran = app.ask(id, asks, Some("more"), None).await;
        assert_eq!(ran.unwrap().runs, 2, "{asks:?}");
    }
}

/// Git can hang, and everybody else needs that lock, also the daemon to stop.
#[tokio::test]
async fn the_settings_are_read_before_the_running_tasks_are_locked() {
    for &asks in ALL {
        let ended = Ended::new();
        let app = &ended.app;
        let locked = app.scheduler.running();
        let asked = thread::spawn({
            let (scheduler, project) = (app.scheduler.clone(), app.project.clone());
            let runtime = tokio::runtime::Handle::current();
            let id = ended.id;
            move || runtime.block_on(ask(&scheduler, project, id, asks, (None, None)))
        });
        // It is taken after they were read.
        let lock = app.nook.project_lock(&app.project);
        wait_until(DEADLINE, || {
            let is_taken = ProjectLock::try_acquire(&lock).unwrap().is_none();
            is_taken.then_some(()).ok_or("not taken")
        });
        // Whoever reads them from now on fails.
        ended.set(Broken::Settings("[pull_request]", "[pull_request"), true);
        drop(locked);
        asked.join().unwrap().unwrap();
    }
}

/// Such a task starts by itself.
#[tokio::test]
async fn a_task_whose_automatic_retry_waits_in_the_queue_is_refused() {
    let Ended { app, id } = Ended::new();
    let retry = Trigger::AutoRetryAtLimit;
    let retry = StateChanged::new(TaskState::Error, retry, "test".to_owned()).unwrap();
    app.open_store().change_state(id, retry).unwrap();
    for asks in [Asks::Resume, Asks::ResumeOrRetry] {
        let refused = app.ask(id, asks, None, None).await.unwrap_err();
        let says = format!("task {id} cannot be resumed: its agent has not started yet");
        assert!(
            refused.to_string().starts_with(&says),
            "{asks:?}: {refused}"
        );
    }
}
