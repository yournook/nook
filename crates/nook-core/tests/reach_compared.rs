//! What becomes of a task whose agent could read other projects, if a clone of them is not as it was
//! (#566), with a shell script as a fake agent and whole runs of the scheduler.
//! The tests protect `docs/terminal-ui/reach.md#if-another-repository-changed`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use nook_core::environment::Environment;
use nook_core::event::{Event, SignalKind, StateChanged, TaskCreated, Verdict};
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::project::group;
use nook_core::reach::{Reach, Reaches, RepoChanged};
use nook_core::scheduler::Scheduler;
use nook_core::store::EventStore;
use nook_core::supervisor::Supervisor;
use nook_core::task::{Task, TaskState};
use nook_core::transition::Trigger;
use nook_test_support::{
    AgentScript, FakeAgent, SilentFile, Step, TempHome, TestRepo, run_until_stopped, system_path,
    waiter,
};
use tokio::task::LocalSet;
use tokio::time::{sleep, timeout};

/// Long enough for every machine. Nothing waits for it if the code is right.
const PATIENCE: Duration = Duration::from_secs(60);

/// The projects `app`, `api`, and `web`, which are in one group, and a task of `app` whose agent
/// reads the others.
struct Fixture {
    _home: TempHome,
    api: TestRepo,
    web: TestRepo,
    app: ProjectName,
    store: EventStore,
    supervisor: Arc<Supervisor>,
    scheduler: Scheduler,
    task: Task,
}

impl Fixture {
    /// `steps` gives what the agent does, for the clones of `api` and `web`. Before that, it writes
    /// a file in its worktree.
    fn new(steps: impl FnOnce(&Path, &Path) -> Vec<Step>) -> Self {
        let home = TempHome::new();
        let [app, api, web] = ["app", "api", "web"].map(|name| {
            let repo = TestRepo::init(home.path().join("src").join(name));
            repo.write(".gitignore", "build/\n").write("file", "old\n");
            repo.set_user().commit("a commit");
            home.register_project(name, repo.path());
            repo
        });
        let mut agent = FakeAgent::new().write("work", "done\n");
        for step in steps(api.path(), web.path()) {
            agent = agent.step(step);
        }
        app.write_nook_toml(&settings(&agent.write_to(home.path())));
        app.commit("settings");
        let nook = NookDir::new(home.nook_dir());
        let names = ["app", "api", "web"].map(|name| name.parse::<ProjectName>().unwrap());
        group::add(&nook, "shop".parse().unwrap(), &names).unwrap();
        let app = names[0].clone();
        let mut store = EventStore::create(&nook, &app).unwrap();
        let reach = Reach::find(&nook, &app, Reaches::Group).unwrap();
        let worktree = nook.worktrees(&app).join("nook-1");
        let created = |id| {
            let (branch, reason) = (format!("nook/{id}"), "requested".to_owned());
            let mut created = TaskCreated::new(Trigger::Run, branch, worktree, reason).unwrap();
            created.agent = Some("fake".to_owned());
            created.prompt = Some("Do it.".to_owned());
            created.reach = reach;
            created
        };
        let task = store.create_task(created).unwrap();
        // The scheduler starts a task that it did not make only with a retry.
        let crashed = StateChanged::new(task.state, Trigger::DaemonCrashed, "test".to_owned());
        let task = store.change_state(task.id, crashed.unwrap()).unwrap();
        let environment: Environment = [("PATH", system_path())].into_iter().collect();
        let supervisor = Arc::new(Supervisor::with_program(waiter()));
        let scheduler = Scheduler::new(nook, Arc::clone(&supervisor), environment);
        Self {
            _home: home,
            api,
            web,
            app,
            store,
            supervisor,
            scheduler,
            task,
        }
    }

    /// Lets the agent run, and returns the task once it has ended.
    async fn run(&self) -> Task {
        self.start().await;
        self.end().await
    }

    async fn start(&self) {
        let scheduler = &self.scheduler;
        let retried = scheduler.retry(self.app.clone(), self.task.id, None, None);
        retried.await.unwrap();
    }

    async fn recheck(&self) -> Task {
        let scheduler = &self.scheduler;
        let rechecked = scheduler.recheck(self.app.clone(), self.task.id, Vec::new());
        rechecked.await.unwrap();
        self.end().await
    }

    async fn decide(&self, verdict: Verdict) -> Task {
        let scheduler = &self.scheduler;
        let decided = scheduler.decide(self.app.clone(), self.task.id, None, verdict);
        decided.await.unwrap().0
    }

    async fn end(&self) -> Task {
        let end = self.scheduler.wait(&self.app, self.task.id);
        timeout(PATIENCE, end).await.expect("it ends").unwrap()
    }

    /// What was found after each agent.
    fn compared(&self) -> Vec<Vec<RepoChanged>> {
        let events = self.store.events(self.task.id).unwrap().into_iter();
        let compared = events.filter_map(|recorded| match recorded.event {
            Event::ReposCompared(compared) => Some(compared.changed),
            _ => None,
        });
        compared.collect()
    }

    /// What the last checks say about the clones, which is nothing if they did not hold the task
    /// because of one.
    fn signals(&self) -> Vec<String> {
        let events = self.store.events(self.task.id).unwrap().into_iter();
        let last = events.rev().find_map(|recorded| match recorded.event {
            Event::SignalsFound(found) => Some(found.signals),
            _ => None,
        });
        { last.unwrap_or_default().into_iter() }
            .filter(|signal| signal.kind == SignalKind::OtherRepositoryChanged)
            .map(|signal| signal.detail)
            .collect()
    }
}

fn settings(script: &AgentScript) -> String {
    format!(
        "[[agent]]\nname = \"fake\"\nkind = \"claude-code\"\ncommand = \"{}\"\n\
         args = [\"{{prompt}}\"]\n[[gate]]\nname = \"test\"\ncommand = \"true\"\n",
        script.path().display()
    )
}

fn write(dir: &Path, name: &str, contents: &str) -> Step {
    Step::Write {
        path: dir.join(name).display().to_string(),
        contents: contents.to_owned(),
    }
}

fn git(dir: &Path, args: &[&str]) -> Step {
    Step::git(&[&["-C", dir.to_str().unwrap()], args].concat())
}

async fn wait_for(path: &Path) {
    let there = async {
        while !path.exists() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(PATIENCE, there).await.expect("it gets there");
}

/// Each case is a run of its own, all of them at once.
#[tokio::test]
async fn whatever_an_agent_changes_in_another_repository_holds_its_task_for_a_person() {
    type Steps = fn(&Path) -> Vec<Step>;
    let cases: [(Steps, &str); 7] = [
        (|api| vec![write(api, "file", "new\n")], "(file)"),
        (|api| vec![write(api, "new", "")], "(new)"),
        (
            |api| {
                vec![
                    write(api, "file", "new\n"),
                    git(api, &["add", "file"]),
                    write(api, "file", "old\n"),
                ]
            },
            "(file)",
        ),
        (
            |api| {
                vec![
                    write(api, "file", "new\n"),
                    git(api, &["commit", "-q", "-a", "-m", "more"]),
                ]
            },
            "(refs/heads/main moved from",
        ),
        (
            |api| vec![git(api, &["branch", "extra"])],
            "(refs/heads/extra was created",
        ),
        (
            |api| vec![git(api, &["config", "a.b", "c"])],
            "(config a.b changed; the rest is not known, because ",
        ),
        (
            |api| vec![write(api, ".git/hooks/pre-commit", "#!/bin/sh\n")],
            "(hooks/pre-commit changed; the rest is not known, because ",
        ),
    ];
    let local = LocalSet::new();
    let runs = cases.map(|(steps, named)| {
        local.spawn_local(async move {
            let fixture = Fixture::new(|api, _| steps(api));
            let task = fixture.run().await;

            assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
            let [signal] = &fixture.signals()[..] else {
                panic!("{named:?}: {}", task.reason)
            };
            let dir = fixture.api.path().display();
            let begins = format!("the clone of api in {dir} is not as it was before");
            assert!(signal.starts_with(&begins), "{signal}");
            assert!(signal.contains(named), "{named}: {signal}");
            assert!(task.reason.contains(&**signal), "{}", task.reason);
        })
    });
    let all = async {
        for run in runs {
            run.await.unwrap();
        }
    };
    local.run_until(all).await;
}

#[tokio::test]
async fn an_ignored_file_in_another_repository_holds_no_task() {
    let fixture = Fixture::new(|api, _| vec![write(api, "build/out", "made")]);
    fixture.run().await;
    assert!(fixture.api.path().join("build/out").exists());
    assert_eq!(fixture.compared(), [vec![]]);
    assert_eq!(fixture.signals(), [""; 0]);
}

/// Checks alone decide nothing. After the decision, the second agent writes the same again, so
/// nothing is different after it.
#[tokio::test]
async fn a_person_decides_only_once_about_a_change_in_another_repository() {
    let fixture = Fixture::new(|api, _| vec![write(api, "file", "new\n")]);
    fixture.run().await;
    let signals = fixture.signals();
    assert_eq!(signals.len(), 1);
    // Nook has put nothing back.
    let file = std::fs::read_to_string(fixture.api.path().join("file"));
    assert_eq!(file.unwrap(), "new\n");

    let rechecked = fixture.recheck().await;
    assert_eq!(rechecked.state, TaskState::NeedsReview);
    assert_eq!(fixture.signals(), signals, "{}", rechecked.reason);
    // The task still needs a review, because this agent never told Nook anything.
    let reason = "do it again".to_owned();
    fixture.decide(Verdict::Rejected { reason }).await;
    let again = fixture.run().await;
    assert_eq!(again.state, TaskState::NeedsReview);
    assert_eq!(fixture.signals(), [""; 0], "{}", again.reason);
    let compared = fixture.compared();
    assert_eq!(compared.len(), 2);
    assert_eq!((compared[0].len(), compared[1].len()), (1, 0));
}

#[tokio::test]
async fn a_task_passes_once_a_person_approves_it_although_another_repository_changed() {
    let fixture = Fixture::new(|api, _| vec![write(api, "file", "new\n")]);
    fixture.run().await;
    let approved = fixture.decide(Verdict::Approved { reason: None }).await;
    assert_eq!(approved.state, TaskState::Passed, "{}", approved.reason);
}

#[tokio::test]
async fn a_repository_that_cannot_be_compared_holds_the_task_and_hides_no_other() {
    let fixture = Fixture::new(|api, web| {
        let head = api.join(".git/HEAD").display().to_string();
        vec![Step::delete(&head), write(web, "file", "new\n")]
    });

    let task = fixture.run().await;

    assert_eq!(task.state, TaskState::NeedsReview);
    let signals = fixture.signals();
    assert_eq!(signals.len(), 2, "{signals:?}");
    let has = |text: &str| signals.iter().any(|signal| signal.contains(text));
    let web = fixture.web.path().display();
    assert!(
        has("could not find out whether the clone of api"),
        "{signals:?}"
    );
    assert!(
        has(&format!("the clone of web in {web} is not as it was")),
        "{signals:?}"
    );
}

/// The task is an Error, so nobody has seen it as something to decide about. The next checks still
/// have it.
#[tokio::test]
async fn what_a_stopped_agent_changed_is_found_and_holds_the_task_after_a_retry() {
    let fixture = Fixture::new(|api, _| {
        // The second agent finds the file and ends.
        let stays = format!(
            "if [ ! -e file.was ]; then touch file.was; touch waits; {}; fi",
            run_until_stopped()
        );
        vec![
            write(api, "file", "new\n"),
            Step::git(&["-c", &format!("alias.stays=!{stays}"), "stays"]),
        ]
    });
    fixture.start().await;
    wait_for(&fixture.task.worktree.join("waits")).await;
    let stopped = fixture.scheduler.stop(&fixture.app, fixture.task.id);
    let task = timeout(PATIENCE, stopped).await.unwrap().unwrap();

    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    let compared = fixture.compared();
    assert_eq!(compared.len(), 1);
    assert_eq!(compared[0][0].files, ["file"]);

    let task = fixture.run().await;
    assert_eq!(task.state, TaskState::NeedsReview, "{}", task.reason);
    let signals = fixture.signals();
    assert_eq!(signals.len(), 1, "{signals:?}");
    let run = task.runs - 1;
    assert!(
        signals[0].contains(&format!("the agent of run {run} (")),
        "{signals:?}"
    );
}

/// The agent ends at once, and what it started in the background ignores the signal and writes a
/// moment later.
#[tokio::test]
async fn what_the_agent_leaves_running_in_a_shutdown_is_waited_for_before_the_comparison() {
    let gates = TempHome::new();
    let (ignores, go) = (gates.path().join("ignores"), gates.path().join("go"));
    let fixture = Fixture::new(|api, _| {
        vec![
            Step::Background(vec![
                Step::IgnoreSigterm,
                write(gates.path(), "ignores", ""),
                Step::WaitForFile(go.clone()),
                write(api, "file", "new\n"),
            ]),
            Step::RunUntilStopped,
        ]
    });
    fixture.start().await;
    wait_for(&ignores).await;

    let lets_write = async {
        // Whoever does not wait for it compares in this time. If the machine is so slow that it is
        // killed before it writes, there is nothing to find.
        let compared = async {
            while fixture.compared().is_empty() {
                sleep(Duration::from_millis(10)).await;
            }
        };
        let _ = timeout(Duration::from_secs(1), compared).await;
        std::fs::write(&go, "").unwrap();
    };
    let (stopped, ()) = tokio::join!(fixture.supervisor.shutdown(), lets_write);
    stopped.unwrap();
    let task = fixture.end().await;

    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    let compared = fixture.compared();
    assert_eq!(compared.len(), 1);
    let found = compared[0].iter().flat_map(|repo| &repo.files);
    let found: Vec<_> = found.map(String::as_str).collect();
    let file = std::fs::read_to_string(fixture.api.path().join("file")).unwrap();
    assert_eq!(found.contains(&"file"), file == "new\n", "{compared:?}");
}

/// As on a network disk that is gone: Git waits in a filter that the clone always had.
#[tokio::test]
async fn a_stop_ends_a_comparison_that_does_not_end_and_a_person_knows_that() {
    let silent_home = TempHome::new();
    let silent = SilentFile::new(silent_home.path().join("silent"));
    let fixture = Fixture::new(|api, _| {
        vec![
            write(silent_home.path(), "silent.slow", ""),
            write(api, "file", "new\n"),
        ]
    });
    silent.hold_up(&fixture.api);
    fixture.start().await;
    wait_for(&silent.asked()).await;

    let stopped = fixture.scheduler.stop(&fixture.app, fixture.task.id);
    // Much shorter than the limit of a look.
    let task = timeout(Duration::from_secs(30), stopped).await;

    let task = task.expect("it does not wait for the disk").unwrap();
    assert_eq!(task.state, TaskState::Error, "{}", task.reason);
    let compared = fixture.compared();
    let why: Vec<_> = { compared[0].iter() }
        .map(|repo| repo.not_compared.as_deref().unwrap_or("compared"))
        .collect();
    assert_eq!(why, ["the agent was interrupted by the user"; 2]);
}
