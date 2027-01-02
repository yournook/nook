use std::fs;
use std::path::Path;
use std::process::Stdio;

use nook_protocol::open_terminal::OpenTerminals;
use nook_protocol::task::TaskState;
use nook_test_support::{run_until_stopped, system_path};
use tokio::process::Command;
use tokio::time::{pause, resume, timeout};

use super::*;
use crate::service::engine::Engine;
use crate::service::peer::Peer;
use crate::service::protocol::{Reply, Request, Response};
use crate::service::scheduler::fixture::{App, DEADLINE, DO_NOTHING, HOLD, until};
use crate::system::error::describe_now;
use crate::system::launch::Output;
use crate::system::supervisor::{GRACE, Role, Supervisor};

mod devices;
mod in_use;
mod lead;

const SIZE: TerminalSize = TerminalSize::DEFAULT;

/// A project with a task that passed, and what the daemon found in the login shell of the person.
struct Terminals {
    app: App,
    task: TaskId,
}

impl Terminals {
    async fn new(nook_toml: &str) -> Self {
        Self::with_shell(nook_toml, "/bin/sh").await
    }

    async fn with_shell(nook_toml: &str, shell: &str) -> Self {
        let mut app = App::new(nook_toml);
        let home = app.home.path().display().to_string();
        let environment = [
            ("PATH", system_path().to_owned()),
            ("HOME", home),
            ("SHELL", shell.to_owned()),
            ("OF_THE_PERSON", "yes".to_owned()),
            ("NOOK_TASK_ID", "99".to_owned()),
        ];
        let environment = environment.into_iter().collect();
        let supervisor = Arc::new(Supervisor::new());
        app.scheduler = Scheduler::new(app.nook.clone(), supervisor, environment);
        let task = app.run("a prompt").await.id;
        Self { app, task }
    }

    fn of_task(&self) -> TerminalOf {
        shell::of_task(&self.app.project, self.task)
    }

    fn of_clone(&self) -> TerminalOf {
        TerminalOf {
            project: self.app.project.clone(),
            task: None,
        }
    }

    async fn try_open(&self, of: &TerminalOf) -> Result<Opened, String> {
        let opens = self.app.scheduler.open_terminal(of.clone(), None);
        let opened = timeout(DEADLINE, opens).await.expect("it answers");
        opened.map_err(|error| describe(&error))
    }

    async fn attach(&self, of: &TerminalOf) -> Attachment {
        let attached = self.app.scheduler.attach_terminal(of.clone(), SIZE).await;
        attached.unwrap()
    }

    /// Returns once the shell has done it. To drop what this returns is to leave.
    async fn types(&self, of: &TerminalOf, line: &str) -> Attachment {
        let client = self.attach(of).await;
        let done = self.app.home.path().join("done");
        let _ = fs::remove_file(&done);
        let line = format!("{line}\necho > '{}'\n", done.display());
        client.keyboard.send(line.into_bytes()).await;
        until("the shell has done it", || done.exists()).await;
        client
    }

    /// Starts a program in the background that runs until it is stopped.
    async fn runs_a_program(&self, of: &TerminalOf) -> Attachment {
        let script = self.app.home.path().join("program");
        fs::write(&script, script_of_a_program()).unwrap();
        let line = format!("sh '{}' &", script.display());
        let client = self.types(of, &line).await;
        let shell = self.shell(of);
        until("it runs", || !shell.state().unwrap().programs.is_empty()).await;
        client
    }

    async fn open_from(&self, device: &str, of: &TerminalOf) -> Opened {
        let device = Some(device.to_owned());
        let opens = self.app.scheduler.open_terminal(of.clone(), device);
        opens.await.unwrap()
    }

    fn shell(&self, of: &TerminalOf) -> Arc<Shell> {
        let seat = self.app.scheduler.0.terminals.seat(of);
        seat.program().expect("the terminal is open")
    }

    fn is_open(&self, of: &TerminalOf) -> bool {
        let seat = self.app.scheduler.0.terminals.seat(of);
        seat.program().is_some()
    }

    async fn close(&self, of: &TerminalOf) -> bool {
        let closes = self.app.scheduler.close_terminal(of.clone());
        timeout(DEADLINE, closes).await.expect("it ends").unwrap()
    }

    fn task(&self) -> Task {
        self.app.open_store().task(self.task).unwrap()
    }

    async fn clean(&self) -> Result<(), String> {
        let (scheduler, project) = (&self.app.scheduler, self.app.project.clone());
        let cleaned = scheduler.clean(project, self.task).await;
        cleaned.map(drop).map_err(|error| describe_now(&error))
    }

    async fn drop_task(&self) -> Result<(), String> {
        let (scheduler, project) = (&self.app.scheduler, self.app.project.clone());
        let dropped = scheduler.drop_task(project, self.task, None).await;
        dropped.map(drop).map_err(|error| describe_now(&error))
    }
}

fn script_of_a_program() -> String {
    format!(
        "echo $$ > \"$HOME/program-id\"\nexec {}\n",
        run_until_stopped()
    )
}

/// Also the files in the directories below it.
fn files_in(dir: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path());
    let files = entries.flat_map(|path| {
        if path.is_dir() && !path.is_symlink() {
            files_in(&path)
        } else {
            vec![path]
        }
    });
    files.collect()
}

#[tokio::test]
async fn it_is_the_login_shell_in_the_worktree_or_the_clone_without_anything_of_an_agent() {
    let toml = format!("{DO_NOTHING}[env]\nOF_THE_PROJECT = \"yes\"\n");
    let terminals = Terminals::new(&toml).await;
    let clone = terminals.app.repo.path().to_owned();
    for (of, dir) in [
        (terminals.of_task(), terminals.task().worktree),
        (terminals.of_clone(), clone),
    ] {
        assert!(!terminals.try_open(&of).await.unwrap().was_open);
        let out = terminals.app.home.path().join("out");
        let line = format!("(pwd -P; echo \"$0\"; env) > '{}'", out.display());
        terminals.types(&of, &line).await;

        let said = fs::read_to_string(&out).unwrap();
        let mut lines = said.lines();
        let dir = fs::canonicalize(dir).unwrap();
        assert_eq!(lines.next(), dir.to_str());
        assert_eq!(lines.next(), Some("-sh"), "it is a login shell");
        assert!(said.contains("OF_THE_PERSON=yes"), "{said}");
        for not_there in ["OF_THE_PROJECT", "NOOK_", "TMPDIR="] {
            assert!(!said.contains(not_there), "{not_there}: {said}");
        }
        assert_eq!(terminals.app.scheduler.supervisor().agents(), []);

        let again = terminals.try_open(&of).await.unwrap();
        assert!(again.was_open, "whoever comes back finds the same one");
        assert!(terminals.close(&of).await);
        assert!(!terminals.close(&of).await);
    }
}

/// Protects `docs/security-model.md#the-terminal-of-a-person`.
#[tokio::test]
async fn nothing_that_it_prints_is_kept_or_said_to_anybody_but_its_clients() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let of = terminals.of_task();
    terminals.try_open(&of).await.unwrap();
    let _client = terminals.types(&of, "echo sec''ret").await;

    let app = &terminals.app;
    for file in files_in(app.home.path()) {
        let text = fs::read(&file).unwrap_or_default();
        let has_it = text.windows(6).any(|part| part == b"secret");
        assert!(!has_it, "{}", file.display());
    }
    let details = app
        .scheduler
        .task_details(&app.project, terminals.task)
        .await;
    let tasks = app.scheduler.tasks(&app.project).await;
    let said = format!("{:?} {:?}", details.unwrap(), tasks.unwrap());
    assert!(said.contains("has_terminal: true"), "{said}");
    assert!(
        !said.contains("secret") && !said.contains("sec''ret"),
        "{said}"
    );
}

/// Protects `docs/security-model.md#the-terminal-of-a-person`. What only the client has, such as the
/// name of the program that asks, does not count.
#[tokio::test]
async fn neither_an_agent_nor_a_lead_opens_it_or_learns_what_is_on_its_screen() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let (open, closed) = (terminals.of_task(), terminals.of_clone());
    terminals.try_open(&open).await.unwrap();
    drop(terminals.types(&open, "echo a-secret").await);
    let scheduler = &terminals.app.scheduler;
    let engine = Engine::new(scheduler.clone());
    let supervisor = scheduler.supervisor();
    let mut command = Command::new("sh");
    command.args(["-c", &format!("exec {}", run_until_stopped())]);
    let roles = [
        Role::Task,
        Role::Lead { asks: true },
        Role::Lead { asks: false },
    ];
    for role in roles {
        let output = Output::To([Stdio::null(), Stdio::null()]);
        let (agent, _waits) = supervisor.launch(&command, output, Some(role)).unwrap();
        for of in [&open, &closed] {
            let of = || of.clone();
            for request in [
                Request::OpenTerminal {
                    of: of(),
                    device: None,
                },
                Request::AttachTerminal {
                    of: of(),
                    size: SIZE,
                },
                Request::CloseTerminal { of: of() },
            ] {
                let told = format!("{role:?}: {request:?}");
                let reply = engine.handle(request, Peer::with_id(agent.pgid)).await;
                let Reply::One(Response::Error { message, .. }) = reply else {
                    panic!("{told} was not refused");
                };
                assert!(message.contains("a person has to"), "{told}: {message}");
                assert!(!message.contains("a-secret"), "{told}: {message}");
            }
        }
        supervisor.stop(agent.pgid).await.unwrap();
    }
    assert!(terminals.is_open(&open) && !terminals.is_open(&closed));
    let (of, size) = (open, SIZE);
    let request = Request::AttachTerminal { of, size };
    let reply = engine.handle(request, Peer::own()).await;
    assert!(matches!(reply, Reply::Session(_)), "the person gets it");
}

#[tokio::test]
async fn it_goes_on_without_a_client_and_ends_with_all_that_it_started() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let (of, scheduler) = (terminals.of_task(), &terminals.app.scheduler);
    let mut changes = scheduler.terminal_changes();
    terminals.try_open(&of).await.unwrap();
    changes.changed().await.unwrap();
    let open = scheduler.open_terminals(&terminals.app.project);
    let only_task = OpenTerminals {
        clone: false,
        tasks: vec![terminals.task],
    };
    assert_eq!(open, only_task);
    drop(terminals.runs_a_program(&of).await);
    let shell = terminals.shell(&of);
    assert_eq!(shell.state().unwrap().clients, 0);

    let mut client = terminals.attach(&of).await;
    client.keyboard.send(b"exit\n".to_vec()).await;
    while timeout(DEADLINE, client.next())
        .await
        .unwrap()
        .unwrap()
        .is_some()
    {}

    timeout(DEADLINE, shell.until_over()).await.unwrap();
    assert_eq!(shell.state().unwrap().programs, [""; 0]);
    assert!(!terminals.is_open(&of));
    let open = scheduler.open_terminals(&terminals.app.project);
    assert_eq!(open, OpenTerminals::default());
    let attached = scheduler.attach_terminal(of, SIZE).await;
    assert!(describe(&attached.unwrap_err()).contains("`nook terminal` opens it"));
}

#[tokio::test]
async fn the_worktree_stays_while_somebody_uses_its_terminal() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let of = terminals.of_task();
    let state = terminals.task().state;
    terminals.try_open(&of).await.unwrap();
    fs::write(terminals.task().worktree.join("new"), "x").unwrap();
    let close = format!("`nook terminal {} --close` ends that", terminals.task);

    let client = terminals.attach(&of).await;
    for refused in [terminals.clean().await, terminals.drop_task().await] {
        let refused = refused.unwrap_err();
        assert!(
            refused.contains("its terminal is open on a screen; "),
            "{refused}"
        );
        assert!(refused.contains(&close), "{refused}");
    }
    drop(client);
    drop(terminals.runs_a_program(&of).await);
    let refused = terminals.drop_task().await.unwrap_err();
    assert!(refused.contains("runs in its terminal; "), "{refused}");
    // Nothing was committed for a drop that did not happen.
    assert!(terminals.task().worktree.join("new").exists());
    assert_eq!(terminals.task().state, state);
    assert!(terminals.is_open(&of));

    assert!(terminals.close(&of).await);
    terminals.try_open(&of).await.unwrap();
    terminals.drop_task().await.unwrap();
    assert!(!terminals.task().worktree.exists());
    assert!(!terminals.is_open(&of), "the shell at its prompt ends");
    let refused = terminals.try_open(&of).await.unwrap_err();
    assert!(
        refused.contains("is closed, so it has no worktree"),
        "{refused}"
    );
}

#[tokio::test]
async fn a_shell_that_nobody_uses_stays_if_the_task_cannot_be_closed() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let of = terminals.of_task();
    terminals.try_open(&of).await.unwrap();
    fs::write(terminals.task().worktree.join("new"), "x").unwrap();

    let refused = terminals.clean().await.unwrap_err();

    assert!(refused.contains("uncommitted changes"), "{refused}");
    assert!(terminals.is_open(&of));
    fs::remove_file(terminals.task().worktree.join("new")).unwrap();
    terminals.clean().await.unwrap();
    assert!(!terminals.is_open(&of));
}

#[tokio::test]
async fn a_task_says_whether_its_agent_works_in_the_same_worktree() {
    let toml = DO_NOTHING.replace(
        "command = \"true\"\nargs = [\"{prompt}\"]",
        &format!("command = \"/bin/sh\"\nargs = [\"-c\", \"{HOLD}\", \"{{prompt}}\"]"),
    );
    let app = App::new(&toml);
    app.write_hold();
    let id = app.request().await;
    let of = shell::of_task(&app.project, id);
    let is_running = || app.open_store().task(id).unwrap().state == TaskState::Running;
    until("the agent runs", is_running).await;

    let opened = app.scheduler.open_terminal(of.clone(), None).await.unwrap();
    assert!(opened.agent_works);
    app.let_go();
    app.end(id).await;
    let opened = app.scheduler.open_terminal(of.clone(), None).await.unwrap();
    assert!(opened.was_open && !opened.agent_works);
    app.scheduler.close_terminal(of).await.unwrap();
}

#[tokio::test]
async fn a_task_without_a_worktree_has_no_terminal() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let app = &terminals.app;
    let queued = crate::service::scheduler::fixture::queue_task(&app.nook, &app.project);
    let refused = terminals
        .try_open(&shell::of_task(&app.project, queued))
        .await;
    let refused = refused.unwrap_err();
    assert!(refused.contains("has no worktree yet"), "{refused}");
    let unknown = TerminalOf {
        project: "other".parse().unwrap(),
        task: None,
    };
    terminals.try_open(&unknown).await.unwrap_err();

    fs::remove_dir_all(terminals.task().worktree).unwrap();
    let refused = terminals.try_open(&terminals.of_task()).await.unwrap_err();
    assert!(refused.contains("is not there anymore"), "{refused}");
}

/// A person can look there why the setup failed.
#[tokio::test]
async fn a_task_that_failed_early_has_a_terminal_if_nook_had_made_its_worktree() {
    let setup = format!("{DO_NOTHING}[worktree]\nsetup = \"false\"\n");
    let terminals = Terminals::new(&setup).await;
    let task = terminals.task();
    let failed = (task.previous_state, task.state);
    assert_eq!(failed, (Some(TaskState::Preparing), TaskState::Error));
    terminals.try_open(&terminals.of_task()).await.unwrap();

    let app = App::new(DO_NOTHING);
    fs::write(app.nook.root().join("worktrees"), "not a directory").unwrap();
    let task = app.run("a prompt").await;
    assert_eq!(task.state, TaskState::Error);
    let of = shell::of_task(&app.project, task.id);
    let refused = app.scheduler.open_terminal(of, None).await.unwrap_err();
    let refused = describe(&refused);
    let says = "it ended before nook made one";
    assert!(refused.contains(says), "{refused}");
}

#[tokio::test]
async fn a_restart_waits_for_a_program_and_ends_a_shell_at_its_prompt() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let (of, scheduler) = (terminals.of_clone(), &terminals.app.scheduler);
    terminals.try_open(&of).await.unwrap();
    let client = terminals.runs_a_program(&of).await;
    let (active, busy) = scheduler.plan_restart().await;
    assert_eq!(active, 1);
    let [busy] = &busy[..] else {
        panic!("{busy:?}");
    };
    assert_eq!(busy.of, of);

    let mut closed = std::pin::pin!(scheduler.closed_to_restart());
    pause();
    let waits = timeout(Duration::from_mins(5), &mut closed).await;
    resume();
    assert!(waits.is_err(), "a program runs");
    client.keyboard.send(b"kill %1\n".to_vec()).await;
    timeout(DEADLINE, closed).await.unwrap();

    let shell = terminals.app.scheduler.0.terminals.seat(&of).program();
    if let Some(shell) = shell {
        timeout(DEADLINE, shell.until_over()).await.unwrap();
    }
    let refused = terminals.try_open(&of).await.unwrap_err();
    assert!(refused.contains("stopping"), "{refused}");
}

/// It ignores `SIGTERM`, and would take all of the time that the daemon has to stop.
#[tokio::test]
async fn a_shell_at_its_prompt_does_not_hold_up_the_end_of_the_daemon() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let of = terminals.of_clone();
    terminals.try_open(&of).await.unwrap();
    let _client = terminals.types(&of, "true").await;
    let scheduler = &terminals.app.scheduler;
    let begun = tokio::time::Instant::now();

    let runs = scheduler.close();
    scheduler.supervisor().shutdown().await.unwrap();
    timeout(DEADLINE, runs.join_all()).await.unwrap();

    assert!(begun.elapsed() < GRACE, "{:?}", begun.elapsed());
}

#[tokio::test]
async fn a_project_is_removed_only_if_nobody_uses_its_terminals() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let (app, project) = (&terminals.app, terminals.app.project.clone());
    for of in [terminals.of_clone(), terminals.of_task()] {
        terminals.try_open(&of).await.unwrap();
        let client = terminals.attach(&of).await;
        let refused = app.scheduler.remove_project(project.clone()).await;
        let refused = describe(&refused.unwrap_err());
        let close = format!("`{}` ends that", shell::close_command(of.task));
        assert!(refused.contains(&close), "{refused}");
        drop(client);
    }
    app.scheduler.remove_project(project).await.unwrap();
    assert!(!terminals.is_open(&terminals.of_clone()));
    assert!(!terminals.is_open(&terminals.of_task()));
}

#[tokio::test]
async fn who_follows_the_project_hears_which_terminals_are_open() {
    let terminals = Terminals::new(DO_NOTHING).await;
    let project = terminals.app.project.clone();
    let subscribes = terminals.app.scheduler.subscribe(project, None);
    let mut client = subscribes.await.unwrap();
    let mut hears = async |expected: OpenTerminals| {
        let hears = async {
            loop {
                let news = client.next().await.unwrap();
                if news.contains(&Response::OpenTerminals(expected.clone())) {
                    break;
                }
            }
        };
        timeout(DEADLINE, hears).await.expect("it is said");
    };
    hears(OpenTerminals::default()).await;
    terminals.try_open(&terminals.of_clone()).await.unwrap();
    let clone = OpenTerminals {
        clone: true,
        tasks: Vec::new(),
    };
    hears(clone).await;
    assert!(terminals.close(&terminals.of_clone()).await);
    hears(OpenTerminals::default()).await;
}

#[tokio::test]
async fn what_was_built_in_the_worktree_stays_while_its_terminal_is_open() {
    let reclaims = format!("{DO_NOTHING}[worktree]\nreclaim = [\"out\"]\n");
    let terminals = Terminals::new(&reclaims).await;
    let (app, id) = (&terminals.app, terminals.task);
    fs::write(app.repo.path().join(".git/info/exclude"), "out/\n").unwrap();
    let out = terminals.task().worktree.join("out");
    terminals.try_open(&terminals.of_task()).await.unwrap();
    drop(
        terminals
            .types(&terminals.of_task(), "mkdir out && echo x > out/built")
            .await,
    );
    let reclaim = || app.scheduler.reclaim(&app.project, id).unwrap();
    assert_eq!(reclaim(), [""; 0].map(PathBuf::from));
    assert!(out.join("built").exists());

    assert!(terminals.close(&terminals.of_task()).await);
    assert_eq!(reclaim().len(), 1);
    assert!(!out.exists());
}
