//! What refuses a retry or a resume of a task that has ended refuses that of a retry that the stop
//! holds in the queue too, see [`crate::scheduler::retry_stop`]. The tasks are only recorded, and
//! their worktrees are there.

use std::thread;

use super::*;
use crate::project::ProjectName;
use crate::prompt::{LONGEST_TEXT, NewPrompt};
use crate::queue::Reschedule;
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

/// A task that has ended, and one that ended in the same way and whose automatic retry is held.
struct Both {
    app: App,
    ended: TaskId,
    held: TaskId,
}

impl Both {
    fn new(interactive: bool) -> Self {
        let app = App::with_account();
        let [ended, held] = [(); 2].map(|()| app.record_ended(interactive));
        let mut store = app.open_store();
        let retry = Trigger::AutoRetryAtLimit;
        let retry = StateChanged::new(TaskState::Error, retry, "test".to_owned()).unwrap();
        let retry = retry.resuming(true, false).with_retry(Retry {
            prompt: None,
            agent: "fake".to_owned(),
            interactive: false,
            fix: Vec::new(),
        });
        store.change_state(held, retry).unwrap();
        app.stop_retries();
        assert!(store.holds_retry(held).unwrap());
        Self { app, ended, held }
    }

    fn set(&self, broken: Broken, is_broken: bool) {
        let app = &self.app;
        let or_right = |wrong: &str, right: &str| if is_broken { wrong } else { right }.to_owned();
        for id in [self.ended, self.held] {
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

    /// Checks that `asks` for the task `id` is refused, and that nothing changed. Returns why,
    /// without what the person can do instead, which differs, and without what names the task.
    async fn why_refused(
        &self,
        id: TaskId,
        asks: Asks,
        prompt: Option<&str>,
        agent: Option<&str>,
    ) -> String {
        let events = || self.app.open_store().events(id).unwrap();
        let before = events();
        let refused = self.app.ask(id, asks, prompt, agent).await;
        let refused = refused.expect_err("it is refused").to_string();
        assert_eq!(events(), before, "{asks:?}: {refused}");
        let is_held = self.app.open_store().holds_retry(id).unwrap();
        assert_eq!(is_held, id == self.held, "{asks:?}: {refused}");
        let (why, _) = { refused.split_once("; `nook task retry") }.unwrap_or((&refused, ""));
        let mut why = why.to_owned();
        for name in ["task ", "nook/", "nook-", "record-"] {
            why = why.replace(&format!("{name}{id}"), &format!("{name}N"));
        }
        why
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
    fn record_ended(&self, interactive: bool) -> TaskId {
        let mut store = self.open_store();
        let task = store.create_task(|id| TaskCreated {
            worktree: self
                .nook
                .worktrees(&self.project)
                .join(format!("nook-{id}")),
            prompt: Some(FIRST.to_owned()),
            interactive,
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

/// What a usual retry and resume refuse: what is wrong, what the person asks for with which prompt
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
        (BranchGone, ALL, nothing(), "nook/N"),
        (WorktreeGone, ALL, nothing(), "nook-N"),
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
async fn what_refuses_a_task_that_has_ended_refuses_a_held_retry_for_the_same_reason() {
    let both = Both::new(false);
    for (broken, all_asks, (prompt, agent), says) in refusals() {
        both.set(broken, true);
        for &asks in all_asks {
            let why = async |id| both.why_refused(id, asks, prompt.as_deref(), agent).await;
            let ended = why(both.ended).await;
            assert!(ended.contains(says), "{broken:?} {asks:?}: {ended}");
            assert_eq!(why(both.held).await, ended, "{broken:?} {asks:?}");
        }
        both.set(broken, false);
    }
}

/// So that nothing else was the reason in the list above.
#[tokio::test]
async fn without_a_reason_neither_is_refused() {
    for &asks in ALL {
        let both = Both::new(false);
        for id in [both.ended, both.held] {
            let ran = both.app.ask(id, asks, Some("more"), None).await;
            assert_eq!(ran.unwrap().runs, 2, "{asks:?}");
        }
        assert!(!both.app.open_store().holds_retry(both.held).unwrap());
    }
}

/// Nook tells the agent everything itself, so it has to get that. It does the same check when it
/// starts a run by itself. The user talks to the agent in a usual retry.
#[tokio::test]
async fn an_agent_that_would_be_told_nothing_does_not_get_a_held_retry() {
    let both = Both::new(true);
    let (app, held) = (&both.app, both.held);
    let says = "does not get a prompt when it works alone";
    both.set(
        Broken::Settings("args = [\"{prompt}\"]", "args = [\"chat\"]"),
        true,
    );
    for (asks, agent) in [
        (Asks::Retry, None),
        (Asks::Retry, Some("fake")),
        (Asks::Resume, None),
        (Asks::ResumeOrRetry, None),
    ] {
        let why = both.why_refused(held, asks, Some("more"), agent).await;
        assert!(why.contains(says), "{asks:?}: {why}");
    }
    let change = Reschedule {
        agent: Some("fake".to_owned()),
        ..Reschedule::default()
    };
    let changed = app.scheduler.change_task(app.project.clone(), held, change);
    let changed = changed.await.unwrap_err().to_string();
    assert!(changed.contains(says), "{changed}");
    let details = async || app.scheduler.task_details(&app.project, held).await;
    let why = details().await.unwrap().cannot_resume.unwrap();
    assert!(why.contains(says), "{why}");

    both.set(
        Broken::Settings("args = [\"{prompt}\"]", "args = [\"chat\"]"),
        false,
    );
    assert_eq!(details().await.unwrap().cannot_resume, None);
    // Nobody is there to say it on the terminal.
    for &asks in ALL {
        let why = both.why_refused(held, asks, Some(" "), None).await;
        assert!(why.contains("the prompt is empty"), "{asks:?}: {why}");
    }
    app.ask(held, Asks::Resume, None, None).await.unwrap();
    let history = app.open_store().history(held).unwrap();
    assert!(!history.talks(), "it works alone, as Nook had planned");
}

/// A held retry is told the first text again if a person repeats it, and a usual run is not.
#[tokio::test]
async fn a_repeated_text_for_which_there_is_no_room_is_refused_for_a_held_retry() {
    for &asks in ALL {
        let both = Both::new(false);
        // There is room for it after the first text, and not for that a second time.
        let long = "x".repeat(LONGEST_TEXT - 2 * FIRST.len() + 1);
        let new = NewPrompt {
            text: long.clone(),
            expects: None,
        };
        both.app.open_store().edit_prompt(both.held, &new).unwrap();
        let why = both.why_refused(both.held, asks, Some(FIRST), None).await;
        assert!(why.contains("too long"), "{asks:?}: {why}");
        // The last one is there once.
        let ran = both.app.ask(both.held, asks, Some(&long), None).await;
        ran.unwrap();
    }
}

/// The person wrote nothing new, so nothing has to fit after what is there.
#[tokio::test]
async fn a_held_retry_goes_on_without_a_text_if_the_last_one_only_repeated_the_first() {
    let app = App::with_account();
    let id = app.record_ended(false);
    let mut store = app.open_store();
    let mut change = |from, trigger, retry| {
        let change = StateChanged::new(from, trigger, "test".to_owned()).unwrap();
        let change = match retry {
            Some(prompt) => change.resuming(true, false).with_retry(Retry {
                prompt,
                agent: "fake".to_owned(),
                interactive: false,
                fix: Vec::new(),
            }),
            None => change,
        };
        store.change_state(id, change).unwrap();
    };
    let long = "x".repeat(LONGEST_TEXT - 2 * FIRST.len() + 1);
    for prompt in [long, FIRST.to_owned()] {
        change(TaskState::Error, Trigger::Resume, Some(Some(prompt)));
        change(TaskState::Preparing, Trigger::PreparationSucceeded, None);
        change(TaskState::Running, Trigger::AgentFailed, None);
    }
    change(TaskState::Error, Trigger::AutoRetryAtLimit, Some(None));
    app.stop_retries();
    let history = store.history(id).unwrap();
    assert_eq!(history.last_asked(), Some(FIRST));
    history.ensure_all_fits(FIRST).unwrap_err();
    assert!(store.holds_retry(id).unwrap());

    app.ask(id, Asks::ResumeOrRetry, None, None).await.unwrap();
}

/// Git can hang, and everybody else needs that lock, also the daemon to stop.
#[tokio::test]
async fn the_settings_for_a_held_retry_are_read_before_the_running_tasks_are_locked() {
    for &asks in ALL {
        let both = Both::new(false);
        let app = &both.app;
        let locked = app.scheduler.running();
        let asked = thread::spawn({
            let (scheduler, project) = (app.scheduler.clone(), app.project.clone());
            let runtime = tokio::runtime::Handle::current();
            let held = both.held;
            move || runtime.block_on(ask(&scheduler, project, held, asks, (None, None)))
        });
        // It is taken after they were read.
        let lock = app.nook.project_lock(&app.project);
        wait_until(DEADLINE, || {
            let is_taken = ProjectLock::try_acquire(&lock).unwrap().is_none();
            is_taken.then_some(()).ok_or("not taken")
        });
        // Whoever reads them from now on fails.
        both.set(Broken::Settings("[pull_request]", "[pull_request"), true);
        drop(locked);
        asked.join().unwrap().unwrap();
    }
}

/// Such a task starts by itself, and only the stop lets a person take over its run.
#[tokio::test]
async fn a_retry_that_nothing_holds_back_is_refused_until_its_agent_has_started() {
    let Both { app, held, .. } = Both::new(false);
    app.open_store().allow_retries().unwrap();

    for asks in [Asks::Resume, Asks::ResumeOrRetry] {
        let refused = app.ask(held, asks, None, None).await.unwrap_err();
        let says = format!("task {held} cannot be resumed: its agent has not started yet");
        assert!(
            refused.to_string().starts_with(&says),
            "{asks:?}: {refused}"
        );
    }
}
