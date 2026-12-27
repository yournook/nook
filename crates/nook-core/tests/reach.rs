//! What the agent of a task gets that reads other projects (#566), with a shell script as a fake
//! agent and whole runs of the scheduler. Nothing but a test makes such a task yet.

use std::fs;
use std::os::unix::fs::symlink;
use std::sync::Arc;
use std::time::Duration;

use nook_core::Error;
use nook_core::environment::Environment;
use nook_core::event::{Event, StateChanged, TaskCreated};
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::project::group::{self, GroupKey};
use nook_core::prompt::LONGEST_TEXT;
use nook_core::queue::Reschedule;
use nook_core::reach::{Reach, Reaches, ReposGiven};
use nook_core::scheduler::Scheduler;
use nook_core::store::EventStore;
use nook_core::supervisor::Supervisor;
use nook_core::task::{Task, TaskState};
use nook_core::transition::Trigger;
use nook_test_support::{AgentScript, FakeAgent, Step, TempHome, TestRepo, system_path, waiter};
use serde_json::{Value, json};
use tokio::time::timeout;

const PROJECTS: [&str; 3] = ["app", "api", "web"];

/// A `nook.toml` with two agents: `fake`, which is `script` and has the line `kind`, and `bare`,
/// which has no kind.
fn settings(kind: &str, script: &AgentScript) -> String {
    format!(
        "[[agent]]\nname = \"fake\"\n{kind}\ncommand = \"{}\"\n\
         args = [\"--restricted\", \"--\", \"{{prompt}}\"]\ninteractive_args = [\"{{prompt}}\"]\n\
         [[agent]]\nname = \"bare\"\ncommand = \"true\"\nargs = [\"{{prompt}}\"]\n\
         [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
        script.path().display()
    )
}

/// The projects `app`, `api`, and `web`, of which the first two are in the group "shop". The
/// agents of `app` record their arguments and exit with code 1.
struct Fixture {
    home: TempHome,
    nook: NookDir,
    repos: Vec<TestRepo>,
    app: ProjectName,
    store: EventStore,
    scheduler: Scheduler,
    script: AgentScript,
}

impl Fixture {
    /// `kind` is the line of the `[[agent]]` with its kind, or empty.
    fn new(kind: &str) -> Self {
        let home = TempHome::new();
        let script = FakeAgent::new()
            .step(Step::RecordArgs)
            .exit(1)
            .write_to(home.path());
        let repos: Vec<_> = { PROJECTS.iter() }
            .map(|name| {
                let repo = TestRepo::init(home.path().join("src").join(name));
                repo.write_nook_toml(&settings(kind, &script));
                repo.commit("a commit");
                home.register_project(name, repo.path());
                repo
            })
            .collect();
        let nook = NookDir::new(home.nook_dir());
        let [app, api, _] = PROJECTS.map(|name| name.parse::<ProjectName>().unwrap());
        group::add(&nook, "shop".parse().unwrap(), &[app.clone(), api]).unwrap();
        let store = EventStore::create(&nook, &app).unwrap();
        let environment: Environment = [("PATH", system_path())].into_iter().collect();
        let supervisor = Arc::new(Supervisor::with_program(waiter()));
        let scheduler = Scheduler::new(nook.clone(), supervisor, environment);
        Self {
            home,
            nook,
            repos,
            app,
            store,
            scheduler,
            script,
        }
    }

    /// Runs a task of `app` whose agent is to read as far as `reaches` says.
    async fn run(&mut self, reaches: Reaches) -> Task {
        let task = self.create(reaches);
        self.retry(&task).await
    }

    /// Such a task, which has no worktree yet and starts with a retry.
    fn create(&mut self, reaches: Reaches) -> Task {
        self.create_asked(reaches, "Do it.")
    }

    fn create_asked(&mut self, reaches: Reaches, prompt: &str) -> Task {
        let reach = Reach::find(&self.nook, &self.app, reaches).unwrap();
        let worktree = self.nook.worktrees(&self.app).join("nook-1");
        let created = |id| {
            let (branch, reason) = (format!("nook/{id}"), "requested".to_owned());
            let mut created = TaskCreated::new(Trigger::Run, branch, worktree, reason).unwrap();
            created.agent = Some("fake".to_owned());
            created.prompt = Some(prompt.to_owned());
            created.reach = reach;
            created
        };
        let task = self.store.create_task(created).unwrap();
        // The scheduler starts a task that it did not make only with a retry.
        let reason = "test".to_owned();
        let crashed = StateChanged::new(task.state, Trigger::DaemonCrashed, reason).unwrap();
        self.store.change_state(task.id, crashed).unwrap()
    }

    /// Takes the kind of `fake` out of the settings of `app`, as a person can at any time.
    fn remove_kind(&self) {
        self.repos[0].write_nook_toml(&settings("", &self.script));
        self.repos[0].commit("an agent without a kind");
    }

    async fn retry(&self, task: &Task) -> Task {
        let scheduler = &self.scheduler;
        let retried = scheduler.retry(self.app.clone(), task.id, None, None);
        retried.await.unwrap();
        self.end(task).await
    }

    /// The task once it has ended.
    async fn end(&self, task: &Task) -> Task {
        let end = self.scheduler.wait(&self.app, task.id);
        let end = timeout(Duration::from_secs(60), end).await;
        end.expect("it ends").unwrap()
    }

    /// What was recorded about the other repositories, in each run.
    fn repos_given(&self, task: &Task) -> Vec<ReposGiven> {
        let events = self.store.events(task.id).unwrap().into_iter();
        let repos = events.filter_map(|recorded| match recorded.event {
            Event::ReposGiven(repos) => Some(repos),
            _ => None,
        });
        repos.collect()
    }

    /// The directories with which the last agent was started, the settings that it got, and its
    /// text.
    fn got(&self) -> (Vec<String>, Value, String) {
        let args = self.script.args();
        let settings = args.iter().position(|arg| arg == "--settings").unwrap();
        let (dirs, rest) = args.split_at(settings);
        let settings = fs::read_to_string(&rest[1]).unwrap();
        let settings = serde_json::from_str(&settings).unwrap();
        (dirs.to_vec(), settings, args.last().unwrap().clone())
    }
}

const CLAUDE: &str = "kind = \"claude-code\"";

#[tokio::test]
async fn an_agent_gets_the_directories_of_its_reach_and_is_told_about_them() {
    for (reaches, others) in [
        (Reaches::Project, &[][..]),
        (Reaches::Group, &[1]),
        (Reaches::All, &[1, 2]),
    ] {
        let mut fixture = Fixture::new(CLAUDE);

        let task = fixture.run(reaches).await;

        assert_eq!(task.reason, "the agent exited with code 1", "{reaches:?}");
        let dirs = others.iter().map(|&nr| fixture.repos[nr].path());
        let dirs: Vec<_> = dirs.map(|dir| dir.display().to_string()).collect();
        let (added, settings, text) = fixture.got();
        let recorded = fixture.repos_given(&task);
        if others.is_empty() {
            assert_eq!(added, Vec::<String>::new());
            assert_eq!(settings.get("permissions"), None);
            assert!(!text.contains("other projects"), "{text}");
            assert_eq!(recorded, []);
            continue;
        }
        assert_eq!(added[0], "--add-dir");
        assert_eq!(added[1..], dirs);
        let rules = |tool: &str| -> Vec<_> {
            { dirs.iter() }
                .map(|dir| format!("{tool}(/{dir}/**)"))
                .collect()
        };
        assert_eq!(
            settings["permissions"],
            json!({ "allow": rules("Read"), "deny": rules("Edit") })
        );
        let [recorded] = &recorded[..] else {
            panic!("{recorded:?}")
        };
        assert_eq!(recorded.missing, []);
        assert_eq!(recorded.given.len(), dirs.len());
        for ((repo, dir), &nr) in recorded.given.iter().zip(&dirs).zip(others) {
            assert_eq!(repo.dir.display().to_string(), *dir);
            assert_eq!(repo.commit, Some(fixture.repos[nr].head()));
            // It is told about them between what the user wrote and what Nook says about notes.
            let line = format!("- {} is in {dir}, {}", PROJECTS[nr], repo.seen());
            let parts = ["Do it.", &line, "Only read them.", "<nook-note>"];
            let found = parts.map(|part| text.find(part).unwrap_or_else(|| panic!("{part}")));
            assert!(found.is_sorted(), "{found:?} in {text}");
        }
    }
}

/// Linux starts no program with a longer argument, so this is how a task that was accepted could
/// fail because of what Nook says about the projects.
#[tokio::test]
async fn an_agent_with_the_longest_prompt_starts_and_hears_of_the_projects_that_have_room() {
    let mut fixture = Fixture::new(CLAUDE);
    let task = fixture.create_asked(Reaches::All, &"x".repeat(LONGEST_TEXT));
    fixture.retry(&task).await;
    let (_, _, told) = fixture.got();
    let named = |text: &str| PROJECTS.map(|name| text.contains(&format!("\n- {name} is in ")));
    assert_eq!(named(&told), [false, true, true]);

    // As much as fits before it, and then one byte more.
    let most = 128 * 1024 - 1 - told.len();
    for (before, expected) in [(most, [true, true]), (most + 1, [true, false])] {
        let settings = settings(CLAUDE, &fixture.script);
        let longer = format!("\"--\", \"{}{{prompt}}\"", "y".repeat(before));
        let settings = settings.replace("\"--\", \"{prompt}\"", &longer);
        fixture.repos[0].write_nook_toml(&settings);
        fixture.repos[0].commit("more before the prompt");

        let task = fixture.retry(&task).await;

        assert_eq!(task.reason, "the agent exited with code 1");
        let (_, _, told) = fixture.got();
        assert!(told.contains(&"x".repeat(LONGEST_TEXT)));
        assert!(told.contains("Only read them."));
        assert_eq!(named(&told)[1..], expected);
        assert_eq!(told.contains("- 1 more, whose names"), !expected[1]);
        assert!(told.len() < 128 * 1024, "{}", told.len());
    }
}

#[tokio::test]
async fn a_retry_reads_the_same_projects_as_they_are_then_also_without_the_group() {
    let mut fixture = Fixture::new(CLAUDE);
    let task = fixture.run(Reaches::Group).await;
    let reach = task.reach.clone().unwrap();
    let groups = nook_core::project::Registry::load(&fixture.nook)
        .unwrap()
        .groups();
    group::remove(&fixture.nook, &GroupKey::Id(groups[0].id.clone())).unwrap();
    let api = &fixture.repos[1];
    api.git(&["switch", "-q", "-c", "feature"]);

    let task = fixture.retry(&task).await;

    assert_eq!(task.reach, Some(reach.clone()));
    // Nobody knows in which order a test added them.
    assert_eq!(reach.describe(), "api, app · from the lead of shop");
    let seen = |repos: &ReposGiven| repos.given[0].seen();
    let seen: Vec<_> = fixture.repos_given(&task).iter().map(seen).collect();
    let at = |branch| format!("at commit {} on the branch {branch}", api.head());
    assert_eq!(seen, [at("main"), at("feature")]);
    assert!(fixture.got().2.contains(&seen[1]), "{:?}", fixture.got().2);
}

/// What `[env]` says stands for something else in each task.
#[tokio::test]
async fn a_clone_is_missing_where_the_commands_of_this_task_can_write() {
    let mut fixture = Fixture::new(CLAUDE);
    let home = fixture.home.path().to_owned();
    // The directory for temporary files of the first task of `app`, and its home.
    symlink(fixture.repos[1].path(), home.join("tmp-app-1")).unwrap();
    symlink(home.join("src"), home.join("home-app-1")).unwrap();
    let home = home.display();
    fixture.repos[0].write_nook_toml(&format!(
        "[env]\nTMPDIR = \"{home}/tmp-$NOOK_PROJECT-$NOOK_TASK_ID\"\n\
         HOME = \"{home}/home-$NOOK_PROJECT-$NOOK_TASK_ID\"\n\
         [[agent]]\nname = \"fake\"\nkind = \"codex\"\ncommand = \"false\"\n\
         args = [\"--sandbox\", \"workspace-write\", \"{{prompt}}\"]\n\
         sandbox = true\nsandbox_write = [\"~/web\"]\n\
         [[gate]]\nname = \"test\"\ncommand = \"true\"\n"
    ));
    fixture.repos[0].commit("an agent in a sandbox");

    let task = fixture.run(Reaches::All).await;

    let [repos] = &fixture.repos_given(&task)[..] else {
        panic!("{}", task.reason)
    };
    assert_eq!(repos.given, []);
    let missing = repos.missing.iter();
    let missing: Vec<_> = missing
        .map(|it| (&*it.project.label, &*it.reason))
        .collect();
    let why = |nr: usize| {
        let dir = fixture.repos[nr].path().display();
        format!(
            "the sandbox of Codex lets commands write in {dir}, so nothing would keep them from \
             changing files in {dir}"
        )
    };
    assert_eq!(missing, [("api", &*why(1)), ("web", &*why(2))]);
}

/// Whether `asked` was refused because the agent cannot read other projects.
fn is_refused(asked: &Result<Task, Error>) -> bool {
    let error = asked.as_ref().err().map(Error::to_string);
    error.is_some_and(|error| error.contains(CANNOT))
}

const CANNOT: &str = "cannot be given the repositories";

#[tokio::test]
async fn another_run_with_an_agent_that_cannot_read_other_projects_is_refused() {
    let mut fixture = Fixture::new(CLAUDE);
    let task = fixture.run(Reaches::Group).await;
    let events = fixture.store.events(task.id).unwrap();

    let (scheduler, app) = (&fixture.scheduler, &fixture.app);
    let bare = Some("bare".to_owned());
    let retry = scheduler.retry(app.clone(), task.id, None, bare).await;
    assert!(is_refused(&retry), "{retry:?}");
    fixture.remove_kind();
    let conversation = scheduler.start_conversation(app.clone(), task.id).await;
    assert!(is_refused(&conversation), "{conversation:?}");

    // The task keeps all that it has.
    assert_eq!(fixture.store.events(task.id).unwrap(), events);
}

#[tokio::test]
async fn an_agent_that_cannot_read_other_projects_fails_before_a_worktree_is_made() {
    for (reaches, reads) in [(Reaches::Project, false), (Reaches::Group, true)] {
        let mut fixture = Fixture::new(CLAUDE);
        let task = fixture.create(reaches);
        let (scheduler, app) = (&fixture.scheduler, &fixture.app);
        let stopped = scheduler.stop_project(app.clone(), None, false).await;
        stopped.unwrap();
        let retry = scheduler.retry(app.clone(), task.id, None, None).await;
        assert_eq!(retry.unwrap().state, TaskState::Queued);
        for (agent, refused) in [("bare", reads), ("fake", false)] {
            let change = Reschedule {
                agent: Some(agent.to_owned()),
                ..Reschedule::default()
            };
            let changed = scheduler.change_task(app.clone(), task.id, change).await;
            assert_eq!(changed.is_err(), refused, "{agent}: {changed:?}");
            assert_eq!(is_refused(&changed), refused, "{agent}: {changed:?}");
        }

        fixture.remove_kind();
        scheduler.start_project(app.clone()).await.unwrap();
        let task = fixture.end(&task).await;

        assert_eq!(task.state, TaskState::Error);
        assert_eq!(task.reason.contains(CANNOT), reads, "{}", task.reason);
        assert_eq!(task.worktree.exists(), !reads);
        assert_eq!(fixture.repos_given(&task), []);
    }
}
