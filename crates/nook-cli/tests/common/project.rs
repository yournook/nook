use std::fs;
use std::ops::Deref;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use nook_client::{Attempt, Connection};
use nook_core::records::queue::Priority;
use nook_core::records::store::EventStore;
use nook_core::records::task::{Task, TaskState};
use nook_core::service::protocol::{Request, Response};
use nook_core::system::paths::NookDir;
use nook_protocol::event::{Event, TaskCreated};
use nook_test_support::{
    Cli, FakeAgent, FakeCli, FakeGitHub, TempHome, Terminal, TerminalOptions, TestRepo,
    live_processes_in_group, stderr_of, stdout_of, wait_until,
};
use rustix::process::{Signal, kill_process};
use serde_json::Value;

use super::{
    LONG, StopDaemon, is_about_the_branch, is_alive, pid_in_lock, project, task_id,
    wait_for_details,
};

pub const NOOK: &str = env!("CARGO_BIN_EXE_nook");

/// More about the agent can follow.
pub const FAKE: &str = "[[agent]]\nname = \"fake\"\ncommand = \"{home}/agent.sh\"\n";

pub const CLAUDE: &str = "[[agent]]\nname = \"fake\"\nkind = \"claude-code\"\n\
                          command = \"{home}/agent/agent.sh\"\n\
                          args = [\"--print\", \"--\", \"{prompt}\"]\n";

/// When it goes, its daemon stops.
///
/// What only the tests of one file need is in an `impl Project` in that file, or in a type of its
/// own that has a `Project`.
pub struct Project {
    pub home: TempHome,
    pub repo: TestRepo,
    /// More variables for each `nook`.
    pub env: Vec<(&'static str, String)>,
}

impl Drop for Project {
    fn drop(&mut self) {
        drop(StopDaemon(&self.home));
    }
}

impl Project {
    /// The first commit has `files`, as paths and contents, and `settings` as `nook.toml`, where
    /// `{home}` is the path of the home.
    #[track_caller]
    pub fn create(home: TempHome, files: &[(&str, &str)], settings: &str) -> Self {
        let repo = add_project(&home, "app", "repo", files, settings);
        let env = Vec::new();
        Self { home, repo, env }
    }

    /// `settings` come after the agent in `nook.toml`.
    #[track_caller]
    pub fn with_agent(agent: &FakeAgent, settings: &str) -> Self {
        let home = TempHome::new();
        let _ = agent.write_to(home.path());
        Self::create(home, &[], &format!("{FAKE}{settings}"))
    }

    pub fn command(&self, args: &[&str]) -> Command {
        self.command_in(self.repo.path(), args)
    }

    pub fn command_in(&self, dir: &Path, args: &[&str]) -> Command {
        let mut command = self.home.command(NOOK);
        // The shell of whoever runs the tests decides nothing.
        command.args(args).current_dir(dir).env("SHELL", "/bin/sh");
        command.envs(self.env.iter().map(|(name, value)| (name, value)));
        command
    }

    /// No signal may end it.
    #[track_caller]
    pub fn output(&self, args: &[&str]) -> Output {
        output_of(self.command(args))
    }

    /// It must exit with `code`. Only what fails may print something to the standard error, so a
    /// test that expects a warning takes [`warns`](Self::warns).
    #[track_caller]
    pub fn nook(&self, args: &[&str], code: i32) -> Output {
        self.nook_in(self.repo.path(), args, code)
    }

    #[track_caller]
    pub fn nook_in(&self, dir: &Path, args: &[&str], code: i32) -> Output {
        let output = output_of(self.command_in(dir, args));
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        if code != 1 && code != 2 {
            assert_eq!(stderr_of(&output), "", "{args:?}");
        }
        output
    }

    #[track_caller]
    pub fn prints(&self, args: &[&str]) -> String {
        stdout_of(&self.nook(args, 0))
    }

    /// It must succeed, and warn of something.
    #[track_caller]
    pub fn warns(&self, args: &[&str]) -> (String, String) {
        let output = self.output(args);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:?}");
        assert_ne!(output.stderr, b"", "{args:?}: {output:?}");
        (stdout_of(&output), stderr_of(&output))
    }

    /// It must fail with code 1 and print nothing else. Code 2 is for a command line that is not
    /// valid.
    #[track_caller]
    pub fn refused(&self, args: &[&str]) -> String {
        let output = self.nook(args, 1);
        assert_eq!(stdout_of(&output), "", "{args:?}");
        stderr_of(&output)
    }

    #[track_caller]
    pub fn json(&self, args: &[&str]) -> Value {
        serde_json::from_str(&self.prints(args)).expect("the output is JSON")
    }

    #[track_caller]
    pub fn details(&self, id: u64) -> Value {
        self.json(&["status", &id.to_string(), "--json"])["task"].take()
    }

    #[track_caller]
    pub fn wait_for(&self, id: u64, is_so: impl Fn(&Value) -> bool) -> Value {
        wait_for_details(LONG, &self.home, id, || self.details(id), is_so)
    }

    #[track_caller]
    pub fn wait_for_state(&self, id: u64, state: &str) -> Value {
        self.wait_for(id, |details| details["state"] == state)
    }

    #[track_caller]
    pub fn wait_until_ended(&self, id: u64) -> Task {
        wait_until(LONG, || {
            let task = self.task(id);
            task.state.is_finished().then_some(()).ok_or(task.state)?;
            Ok::<_, TaskState>(task)
        })
    }

    pub fn nook_dir(&self) -> NookDir {
        NookDir::new(self.home.nook_dir())
    }

    #[track_caller]
    pub fn store(&self) -> EventStore {
        EventStore::open(&self.nook_dir(), &project()).expect("the store should open")
    }

    #[track_caller]
    pub fn tasks(&self) -> Vec<Task> {
        self.store().tasks().expect("the tasks should be read")
    }

    #[track_caller]
    pub fn states(&self) -> Vec<TaskState> {
        self.tasks().into_iter().map(|task| task.state).collect()
    }

    /// In the order of the IDs of the tasks.
    #[track_caller]
    pub fn wait_for_states(&self, expected: &[TaskState]) {
        wait_until(LONG, || {
            let states = self.states();
            (states == expected).then_some(()).ok_or(states)
        });
    }

    #[track_caller]
    pub fn task(&self, id: u64) -> Task {
        let task = self.store().task(task_id(id));
        task.expect("the task should be read")
    }

    #[track_caller]
    pub fn events(&self, id: u64) -> Vec<Event> {
        let events = self.store().events(task_id(id));
        let events = events.expect("the events should be read").into_iter();
        events.map(|recorded| recorded.event).collect()
    }

    /// Without those that the daemon records [when it likes](is_about_the_branch).
    #[track_caller]
    pub fn events_in_order(&self, id: u64) -> Vec<Event> {
        let mut events = self.events(id);
        events.retain(|event| !is_about_the_branch(event));
        events
    }

    /// One task after the other.
    #[track_caller]
    pub fn every_event(&self) -> Vec<Event> {
        let tasks = self.tasks().into_iter();
        tasks
            .flat_map(|task| self.events_in_order(task.id.get()))
            .collect()
    }

    /// Returns the ID of the task. Call it while the daemon runs, because one that starts ends the
    /// active tasks.
    #[track_caller]
    pub fn record_task(&self, state: TaskState, reason: &str) -> u64 {
        let nook = self.nook_dir();
        let created = |id| {
            let branch = format!("nook/{id}");
            TaskCreated {
                worktree: nook.worktrees(&project()).join(branch.replace('/', "-")),
                branch,
                state,
                reason: reason.to_owned(),
                prompt: Some("a prompt".to_owned()),
                agent: Some("fake".to_owned()),
                scope: Vec::new(),
                interactive: false,
                issue: None,
                title: None,
                by_label: false,
                after: Vec::new(),
                blocked_by: Vec::new(),
                priority: Priority::Normal,
                started_by: None,
                holds_merge: false,
            }
        };
        let store = EventStore::create(&nook, &project());
        let task = store.expect("the store should open").create_task(created);
        task.expect("the task should be created").id.get()
    }

    pub fn process_groups(&self, id: u64) -> Vec<u32> {
        let events = self.events(id).into_iter();
        let groups = events.filter_map(|event| match event {
            Event::ProcessGroupStarted(started) => Some(started.pgid),
            _ => None,
        });
        groups.collect()
    }

    /// Also fails if the task started no process.
    #[track_caller]
    pub fn assert_no_process_left(&self, id: u64) {
        let groups = self.process_groups(id);
        assert!(!groups.is_empty(), "no process was started");
        for pgid in groups {
            assert_eq!(live_processes_in_group(pgid), Vec::<u32>::new());
        }
    }

    pub fn worktree(&self, id: u64) -> PathBuf {
        self.nook_dir()
            .worktrees(&project())
            .join(format!("nook-{id}"))
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    #[track_caller]
    pub fn put(&self, name: &str, text: &str) {
        fs::write(self.path(name), text).expect("the file should be written");
    }

    #[track_caller]
    pub fn wait_for_file(&self, name: &str) {
        let path = self.path(name);
        wait_until(LONG, || path.exists().then_some(()).ok_or(name));
    }

    #[track_caller]
    pub fn kill_daemon(&self) {
        let daemon = pid_in_lock(&self.home).expect("a daemon should run");
        kill_process(daemon, Signal::KILL).expect("SIGKILL should be sent");
        wait_until(LONG, || {
            (!is_alive(daemon)).then_some(()).ok_or("still alive")
        });
    }

    #[track_caller]
    pub fn connection(&self) -> Connection {
        match nook_client::attempt(self.nook_dir()) {
            Ok(Attempt::Ready(connection)) => connection,
            _ => panic!("the daemon should answer"),
        }
    }

    #[track_caller]
    pub fn request(&self, request: &Request) -> Response {
        let response = self.connection().request(request);
        response.expect("the daemon should answer")
    }

    #[track_caller]
    pub fn start_conversation(&self, id: u64) -> Response {
        self.request(&Request::StartConversation {
            project: project(),
            task: task_id(id),
            run: None,
        })
    }

    #[track_caller]
    pub fn open(&self, args: &[&str], rows: u16, columns: u16) -> Terminal {
        let size = TerminalOptions::default().size(rows, columns);
        Terminal::spawn(self.command(args), &size)
    }
}

/// Its agent behaves as a real program.
pub struct CliProject {
    pub project: Project,
    /// Its program is `{home}/agent/agent.sh`.
    pub agent: FakeCli,
}

impl CliProject {
    #[track_caller]
    pub fn create(cli: Cli, settings: &str) -> Self {
        let home = TempHome::new();
        let agent = FakeCli::write_to(&home.path().join("agent"), cli);
        let project = Project::create(home, &[], settings);
        Self { project, agent }
    }
}

impl Deref for CliProject {
    type Target = Project;

    fn deref(&self) -> &Project {
        &self.project
    }
}

/// By the name of the program, Nook knows who can sign in.
#[track_caller]
pub fn name_the_agent(project: &CliProject, name: &str) {
    for end in ["", ".body"] {
        let [of, link] = ["agent.sh", name].map(|name| project.path(&format!("agent/{name}{end}")));
        symlink(of, link).expect("the link can be made");
    }
}

/// Its `origin` is on GitHub.
pub struct GitHubProject {
    pub project: Project,
    pub github: FakeGitHub,
}

impl GitHubProject {
    /// See [`Project::create`].
    #[track_caller]
    pub fn create(home: TempHome, files: &[(&str, &str)], settings: &str) -> Self {
        let github = FakeGitHub::new(home.path());
        let project = Project::create(home, files, settings);
        github.be_origin_of(&project.repo);
        Self { project, github }
    }
}

impl Deref for GitHubProject {
    type Target = Project;

    fn deref(&self) -> &Project {
        &self.project
    }
}

/// The repository is in the directory `dir` of `home`. For `files` and `settings` see
/// [`Project::create`].
#[track_caller]
pub fn add_project(
    home: &TempHome,
    name: &str,
    dir: &str,
    files: &[(&str, &str)],
    settings: &str,
) -> TestRepo {
    let repo = TestRepo::init(home.path().join(dir));
    repo.set_user();
    for (path, contents) in files {
        repo.write(path, contents);
    }
    let path = home.path().to_str().expect("the path is UTF-8");
    repo.write_nook_toml(&settings.replace("{home}", path));
    repo.commit("initial commit");
    home.register_project(name, repo.path());
    repo
}

/// Without a terminal. No signal may end it.
#[track_caller]
fn output_of(mut command: Command) -> Output {
    command.stdin(Stdio::null());
    let nook = command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let nook = nook.spawn().expect("nook should run");
    let id = nook.id();
    let output = nook.wait_with_output().expect("nook should run");
    // The daemon logs the ID of every process that it stops because of a task.
    let is_ended_by_itself = output.status.code().is_some();
    assert!(is_ended_by_itself, "process {id}, {command:?}: {output:?}");
    output
}
