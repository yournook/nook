//! What becomes of a task whose agent could read other projects, if a clone of them is not as it was
//! (#566), with a shell script as a fake agent and whole runs of the scheduler.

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
use nook_test_support::{AgentScript, FakeAgent, SilentFile, Step, TempHome, TestRepo, waiter};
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
        let mut store = EventStore::open(&nook, &app).unwrap();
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
        let environment: Environment = [("PATH", "/usr/bin:/bin")].into_iter().collect();
        let scheduler = Scheduler::new(
            nook,
            Arc::new(Supervisor::with_program(waiter())),
            environment,
        );
        Self {
            _home: home,
            api,
            web,
            app,
            store,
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
            "(config a.b changed)",
        ),
        (
            |api| vec![write(api, ".git/hooks/pre-commit", "#!/bin/sh\n")],
            "(hooks/pre-commit changed)",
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

/// The second agent writes the same again, so nothing is different after it.
#[tokio::test]
async fn a_person_decides_only_once_about_a_change_in_another_repository() {
    let fixture = Fixture::new(|api, _| vec![write(api, "file", "new\n")]);
    fixture.run().await;
    assert_eq!(fixture.signals().len(), 1);
    // Nook has put nothing back.
    let file = std::fs::read_to_string(fixture.api.path().join("file"));
    assert_eq!(file.unwrap(), "new\n");

    // The task still needs a review, because this agent never told Nook anything.
    let rechecked = fixture.recheck().await;
    assert_eq!(rechecked.state, TaskState::NeedsReview);
    assert_eq!(fixture.signals(), [""; 0], "{}", rechecked.reason);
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
        let stays = "if [ ! -e file.was ]; then touch file.was; touch waits; \
                     while :; do sleep 0.05; done; fi";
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

/// As on a network disk that is gone: Git waits in a filter of the clone, after it has made
/// `asked`.
#[tokio::test]
async fn a_stop_ends_a_comparison_that_does_not_end_and_a_person_knows_that() {
    let silent_home = TempHome::new();
    let silent = SilentFile::new(silent_home.path().join("silent"));
    let asked = silent_home.path().join("asked");
    let filter = format!(
        "touch '{}'; cat '{}'",
        asked.display(),
        silent.path().display()
    );
    let fixture = Fixture::new(|api, _| {
        vec![
            git(api, &["config", "filter.wait.clean", &filter]),
            write(api, ".git/info/attributes", "file filter=wait\n"),
            write(api, "file", "new\n"),
        ]
    });
    fixture.start().await;
    wait_for(&asked).await;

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
