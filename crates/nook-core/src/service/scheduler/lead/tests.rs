use std::fs;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::PathBuf;
use std::process::Stdio;

use nook_test_support::{TempHome, keep_printing, test_is_there, write_executable};
use tokio::time::timeout;

use super::*;
use crate::records::activity::Session;
use crate::service::scheduler::fixture::{App, DEADLINE, HOLD, until};
use crate::service::scheduler::request::Work;
use crate::service::scheduler::restarted_checks_tests::{kill, restart};
use crate::system::spawn;

/// The agents of the project `app`. The script notes in `run-<n>/` how it was started, and does each
/// line that is typed as a command.
struct Talks {
    app: App,
}

impl Talks {
    /// One whose first agent has this `kind`.
    fn new(kind: &str) -> Self {
        Self::with(&format!(
            "[env]\nOF_THE_PROJECT = \"yes\"\n\
             [[agent]]\nname = \"alone\"\ncommand = \"/bin/sh\"\n\
             args = [\"-c\", \"{HOLD}\", \"{{prompt}}\"]\n\
             [[agent]]\nname = \"talks\"\n{kind}command = \"SCRIPT\"\nargs = [\"{{prompt}}\"]\n\
             interactive_args = [\"--verbose\", \"{{prompt}}\"]\n"
        ))
    }

    fn with(toml: &str) -> Self {
        let home = TempHome::new();
        let script = home.path().join("agent.sh");
        let test_is_there = test_is_there();
        let text = format!(
            "#!/bin/sh\nhome='{}'\nnumber=1\nwhile ! mkdir \"$home/run-$number\" 2>/dev/null; do {test_is_there} || exit 1; \
             number=$((number + 1)); done\nat=\"$home/run-$number\"\n\
             printf '%s\\n' \"$@\" > \"$at/args\"\npwd -P > \"$at/dir\"\nenv > \"$at/env\"\n\
             mkdir \"$at/started\"\nwhile {test_is_there} && read -r line; do eval \"$line\"; done\n",
            home.path().display(),
        );
        write_executable(&script, &text);
        let toml = toml.replace("SCRIPT", script.to_str().unwrap());
        Self {
            app: App::in_home(home, &toml),
        }
    }

    fn claude() -> Self {
        Self::new("kind = \"claude-code\"\n")
    }

    async fn try_start(&self) -> Result<(), String> {
        let starts = self.app.scheduler.start_lead(self.app.project.clone());
        let started = timeout(DEADLINE, starts).await.expect("it answers");
        started.map_err(|error| describe(&error))
    }

    /// Starts the lead, and waits until the script runs that is the `run`th one.
    async fn start(&self, run: usize) {
        self.try_start().await.unwrap();
        let started = self.of_run(run, "started");
        until("the script runs", || started.exists()).await;
    }

    fn of_run(&self, run: usize, name: &str) -> PathBuf {
        self.app.home.path().join(format!("run-{run}")).join(name)
    }

    fn lines(&self, run: usize, name: &str) -> Vec<String> {
        let text = fs::read_to_string(self.of_run(run, name)).unwrap();
        text.lines().map(str::to_owned).collect()
    }

    /// What follows the option `name` in the arguments of the script.
    fn option(&self, run: usize, name: &str) -> Option<String> {
        let mut args = self.lines(run, "args").into_iter();
        args.find(|arg| arg == name).and_then(|_| args.next())
    }

    async fn types(&self, line: &str) {
        let (scheduler, size) = (&self.app.scheduler, TerminalSize::DEFAULT);
        let attached = scheduler.attach_lead(self.app.project.clone(), size).await;
        let keyboard = attached.unwrap().keyboard;
        keyboard.send(format!("{line}\r").into_bytes()).await;
    }

    async fn until_over(&self) {
        let seat = self.app.scheduler.0.leads.seat(&self.app.project);
        until("the program is over", || seat.program().is_none()).await;
    }

    async fn clear(&self) -> bool {
        let clears = self.app.scheduler.clear_lead(self.app.project.clone());
        timeout(DEADLINE, clears).await.expect("it ends").unwrap()
    }

    /// Writes what an earlier program of the lead left.
    fn record(&self, record: &Record) {
        let file = self.app.nook.lead_record(&self.app.project);
        record.write(&file).unwrap();
    }

    fn roles(&self) -> Vec<Role> {
        let agents = self.app.scheduler.supervisor().agents();
        agents.into_iter().map(|(_, role)| role).collect()
    }
}

#[tokio::test]
async fn a_lead_is_the_first_agent_that_can_talk_and_runs_in_the_project_itself() {
    let talks = Talks::claude();
    talks.start(1).await;

    let repo = fs::canonicalize(talks.app.repo.path()).unwrap();
    assert_eq!(talks.lines(1, "dir"), [repo.display().to_string()]);
    let args = talks.lines(1, "args");
    assert_eq!(args.last().unwrap(), "--verbose", "no prompt: {args:?}");
    assert!(talks.option(1, "--session-id").is_some());
    let settings = talks.option(1, "--settings").unwrap();
    let settings = fs::read_to_string(settings).unwrap();
    assert!(settings.contains("*nook* task approve *"), "{settings}");
    let env = talks.lines(1, "env");
    assert!(env.contains(&"OF_THE_PROJECT=yes".to_owned()), "{env:?}");
    // It is no task, so a `nook` that it runs is not in one either.
    let of_task = |line: &&String| line.starts_with("NOOK_");
    assert_eq!(env.iter().find(of_task), None);
    assert_eq!(talks.app.open_store().tasks().unwrap(), []);
    assert_eq!(talks.roles(), [Role::Lead { asks: true }]);
}

#[tokio::test]
async fn whoever_comes_back_finds_the_same_program_also_if_two_come_at_once() {
    let talks = Talks::claude();
    let (first, second) = tokio::join!(talks.try_start(), talks.try_start());
    first.unwrap();
    second.unwrap();
    talks.start(1).await;
    assert!(!talks.of_run(2, "args").exists());
    let marker = talks.app.home.path().join("typed");
    talks.types(&format!("echo > '{}'", marker.display())).await;
    until("the script has the line", || marker.exists()).await;
}

#[tokio::test]
async fn the_next_talk_goes_on_in_the_conversation_until_it_is_cleared() {
    let mut talks = Talks::claude();
    talks.start(1).await;
    let first = talks.option(1, "--session-id").unwrap();
    // The agent keeps nothing of a conversation in which nobody has said a word.
    talks.types("exit").await;
    talks.until_over().await;
    talks.start(2).await;
    let id = talks.option(2, "--session-id").unwrap();
    assert_ne!(id, first);
    talks.types("true").await;
    talks.types("exit").await;
    talks.until_over().await;

    talks.start(3).await;
    assert_eq!(talks.option(3, "--resume"), Some(id.clone()));
    // The daemon is gone, and with it the program.
    kill(&talks.app).await;
    restart(&mut talks.app).await;
    talks.start(4).await;
    assert_eq!(talks.option(4, "--resume"), Some(id));

    assert!(talks.clear().await);
    assert_eq!(talks.roles(), []);
    assert!(!talks.clear().await);
    talks.start(5).await;
    assert_eq!(talks.option(5, "--resume"), None);
}

#[tokio::test]
async fn a_conversation_that_the_agent_does_not_know_anymore_is_forgotten() {
    let talks = Talks::claude();
    talks.start(1).await;
    talks.types("true").await;
    talks.types("exit").await;
    talks.until_over().await;
    talks.start(2).await;
    let id = talks.option(2, "--resume").unwrap();
    // Any other failure, such as one of the network, is no reason to forget it.
    talks.types("exit 1").await;
    talks.until_over().await;
    talks.start(3).await;
    assert_eq!(talks.option(3, "--resume").as_ref(), Some(&id));
    let says = format!("echo 'No conversation found with session ID: {id}'; exit 1");
    talks.types(&says).await;
    talks.until_over().await;
    talks.start(4).await;
    assert_eq!(talks.option(4, "--resume"), None);
}

#[tokio::test]
async fn a_conversation_goes_on_only_with_the_agent_that_began_it() {
    let talks = Talks::claude();
    for (agent, kind, goes_on) in [
        ("talks", "claude-code", true),
        ("another", "claude-code", false),
        ("talks", "codex", false),
    ] {
        talks.record(&Record {
            agent: agent.to_owned(),
            kind: Some(kind.parse().unwrap()),
            session: Some("6f1c2a5e-0b7d-4c3e-9a48-1d2e3f405162".to_owned()),
            ..Record::default()
        });
        let name = talks.app.project.clone();
        let plan = talks.app.scheduler.blocking(move |it| it.plan_lead(&name));
        let conversation = plan.await.unwrap().conversation;
        assert_eq!(conversation.is_some(), goes_on, "{agent} {kind}");
    }
}

#[tokio::test]
async fn a_conversation_stays_with_the_account_that_was_chosen_when_it_began() {
    let talks = Talks::claude();
    let nook = &talks.app.nook;
    let home = nook.account_home("0000000a".to_owned().try_into().unwrap());
    fs::create_dir_all(&home).unwrap();
    let of_account = format!("CLAUDE_CONFIG_DIR={}", home.display());
    let there = "[[account]]\nid = \"0000000a\"\nkind = \"claude-code\"\nname = \"work\"\n";
    for (run, chosen) in [(1, "[chosen]\nclaude-code = \"0000000a\"\n"), (2, "")] {
        fs::write(nook.accounts_file(), format!("{chosen}{there}")).unwrap();
        talks.start(run).await;
        assert!(talks.lines(run, "env").contains(&of_account), "{run}");
        talks.types("true").await;
        talks.types("exit").await;
        talks.until_over().await;
    }
}

/// Two would be in one conversation.
#[tokio::test]
async fn a_lead_does_not_start_beside_an_earlier_program_that_may_still_run() {
    let talks = Talks::claude();
    // It ends with this test, also if that panics, because its input does.
    let mut earlier = std::process::Command::new("cat");
    earlier.stdin(Stdio::piped()).process_group(0);
    let mut earlier = spawn::spawn_blocking(&mut earlier).unwrap();
    let pgid = earlier.id();
    let record = |started| {
        let leader = Leader {
            pgid,
            started,
            mark: None,
        };
        talks.record(&Record {
            process: Some(ProcessGroupStarted::new(leader, boot_id().unwrap())),
            ..Record::default()
        });
    };

    // Nobody can tell whether it is the program.
    record(None);
    let refused = talks.try_start().await.unwrap_err();
    assert!(refused.contains("may still run"), "{refused}");
    assert!(earlier.try_wait().unwrap().is_none());

    record(group::started(pgid).await);
    talks.start(1).await;
    assert!(earlier.wait().unwrap().signal().is_some());
}

/// Protects `docs/security-model.md#the-lead-of-a-project`.
#[tokio::test]
async fn an_agent_that_nook_cannot_let_ask_is_known_as_such() {
    for kind in ["", "kind = \"codex\"\n", "kind = \"opencode\"\n"] {
        let talks = Talks::new(kind);
        talks.start(1).await;
        assert_eq!(talks.lines(1, "args"), ["--verbose"], "{kind}");
        assert_eq!(talks.roles(), [Role::Lead { asks: false }], "{kind}");
    }
}

/// The daemon starts the agent of the task, so nothing of it is a process of the lead.
/// Protects `docs/security-model.md#the-lead-of-a-project`.
#[tokio::test]
async fn a_task_that_runs_beside_a_lead_has_the_agent_of_a_task() {
    let talks = Talks::claude();
    talks.start(1).await;
    talks.app.write_hold();
    let id = talks.app.request().await;
    let both = [Role::Lead { asks: true }, Role::Task];
    until("the agent runs", || talks.roles() == both).await;
    talks.app.let_go();
    talks.app.end(id).await;

    // The same if a person talks with it.
    let mut talk = talks.app.new_task();
    (talk.agent, talk.work) = (Some("talks".to_owned()), Work::Conversation(None));
    talks.app.scheduler.request(talk).await.unwrap();
    until("the conversation runs", || talks.roles() == both).await;
    talks.app.scheduler.supervisor().shutdown().await.unwrap();
}

#[tokio::test]
async fn a_lead_cannot_start_without_an_agent_that_talks_or_in_a_stopped_project() {
    let talks =
        Talks::with("[[agent]]\nname = \"alone\"\ncommand = \"true\"\nargs = [\"{prompt}\"]\n");
    let refused = talks.try_start().await.unwrap_err();
    assert!(refused.contains("interactive_args"), "{refused}");

    let talks = Talks::claude();
    let (scheduler, project) = (&talks.app.scheduler, &talks.app.project);
    let stops = scheduler.stop_project(project.clone(), None, false);
    stops.await.unwrap();
    let refused = talks.try_start().await.unwrap_err();
    assert!(refused.contains("stopped"), "{refused}");
    assert!(!talks.of_run(1, "args").exists());
}

#[tokio::test]
async fn a_project_is_removed_with_its_lead_unless_that_works() {
    let talks = Talks::claude();
    talks.start(1).await;
    let remove = || {
        let project = talks.app.project.clone();
        talks.app.scheduler.remove_project(project)
    };
    talks.types(&keep_printing("x", 1000)).await;
    until("it works", || {
        let seat = talks.app.scheduler.0.leads.seat(&talks.app.project);
        seat.works()
    })
    .await;
    let refused = remove().await.unwrap_err().to_string();
    assert!(refused.contains("`nook lead`"), "{refused}");

    assert!(talks.clear().await);
    talks.start(2).await;
    let program = talks
        .app
        .scheduler
        .0
        .leads
        .seat(&talks.app.project)
        .program();
    program.unwrap().terminal.watch.in_session(|session, now| {
        *session = Session::new(now - Duration::from_mins(2), false);
    });
    remove().await.unwrap();
    assert_eq!(talks.roles(), []);
    assert!(!talks.app.nook.lead(&talks.app.project).exists());
}

/// A daemon that is to start again waits until no lead does something.
#[tokio::test]
async fn a_restart_ends_only_a_lead_that_does_nothing() {
    let talks = Talks::claude();
    let leads = &talks.app.scheduler.0.leads;
    talks.start(1).await;
    talks.types(&keep_printing("x", 1000)).await;
    let seat = leads.seat(&talks.app.project);
    until("it works", || seat.works()).await;
    // A person who stops the daemon is told how much that would interrupt.
    assert_eq!(talks.app.scheduler.active_tasks(), 1);
    assert!(!leads.close_unless_busy());
    assert!(!seat.program().unwrap().is_ending());

    assert!(talks.clear().await);
    talks.start(2).await;
    let program = seat.program().unwrap();
    program.terminal.watch.in_session(|session, now| {
        *session = Session::new(now - Duration::from_mins(2), false);
    });
    assert!(leads.close_unless_busy());
    // Nobody gets into a conversation that is about to end.
    assert!(program.attach(TerminalSize::DEFAULT).is_none());
    talks.until_over().await;
}

/// Whoever stops the daemon does not wait for the person.
#[tokio::test]
async fn a_lead_ends_with_the_daemon() {
    let talks = Talks::claude();
    talks.start(1).await;
    let (scheduler, project) = (&talks.app.scheduler, &talks.app.project);
    let mut running = scheduler.close();
    let refused = scheduler.clear_lead(project.clone()).await.unwrap_err();
    assert!(refused.to_string().contains("stop"), "{refused}");
    scheduler.supervisor().shutdown().await.unwrap();
    let ended = async { while running.join_next().await.is_some() {} };
    timeout(DEADLINE, ended).await.expect("it ends");
    assert!(scheduler.0.leads.seat(project).program().is_none());
}
