//! A project whose lead is a script. The script does what a test tells it to. It has no hook, so the
//! test says for it what a hook would, with the secret that the script got.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use nook_test_support::{
    TempHome, TestRepo, system_path, test_is_there, wait_until_exists, write_executable,
};
use rustix::process::Pid;
use tokio::time::timeout;

use crate::activity::Session;
use crate::environment::Environment;
use crate::lead::key::LeadKey;
use crate::lead::program::Program;
use crate::lead::protocol::Lead;
use crate::lead::record::Record;
use crate::lead::seat::Seat;
use crate::operation::{Answer, DIR, Message, Said};
use crate::paths::NookDir;
use crate::project::{ProjectName, group};
use crate::protocol::Response;
use crate::recovery::recover;
use crate::scheduler::Scheduler;
use crate::scheduler::fixture::{App, DEADLINE, until};
use crate::supervisor::Supervisor;
use crate::terminal::{Attachment, TerminalSize};

/// What the script says when it is about to wait for the person.
pub(super) const ENDS: Said = Said::Ends { last_message: None };

/// How a message of Nook begins.
pub(super) const FROM_NOOK: &str = "This message is from Nook";

/// The command is relative to the copy, as to a worktree.
pub(super) const TOML: &str = "[[agent]]\nname = \"claude\"\nkind = \"claude-code\"\n\
                               command = \"../../../../../../agent.sh\"\nargs = [\"{prompt}\"]\n\
                               interactive_args = [\"--verbose\", \"--\", \"{prompt}\"]\n";

/// The same script as an agent of Codex, which chooses the ID of a conversation itself.
pub(super) const CODEX: &str = "[[agent]]\nname = \"codex\"\nkind = \"codex\"\n\
                                command = \"../../../../../../agent.sh\"\nargs = [\"{prompt}\"]\n\
                                interactive_args = [\"-m\", \"large\", \"{prompt}\"]\n";

/// Such an ID.
pub(super) const CHOSEN: &str = "0a218508-f669-482b-ad25-ea58910aeb76";

/// Says the version in the file `version` if it is asked for that. Otherwise notes in `run-<n>/` how it
/// was started and what was recorded by then, and does what is in the files `do-<n>` there, one after
/// the other.
pub(super) fn script(home: &Path) -> String {
    let next = "\"$at/do-$number\"";
    let (waits, test_is_there) = (wait_until_exists(next), test_is_there());
    format!(
        "#!/bin/sh\nhome='{}'\n\
         if [ \"$*\" = --version ]; then cat \"$home/version\"; exit; fi\nnumber=1\n\
         while ! mkdir \"$home/run-$number\" 2>/dev/null; do {test_is_there} || exit 1; \
         number=$((number + 1)); done\n\
         at=\"$home/run-$number\"\nnumber=1\n\
         for record in ../../lead.json ../lead.json; do \
         [ -f $record ] && cp $record \"$at/record\"; done\n\
         printf '%s\\n' \"$@\" > \"$at/args\"\npwd > \"$at/dir\"\nenv > \"$at/env\"\n\
         echo $$ > \"$at/pid\"\nmkdir \"$at/started\"\n\
         while :; do {test_is_there} || exit 1\n{waits}\n. {next}\n\
         mv {next} \"$at/did-$number\"\nnumber=$((number + 1))\ndone\n",
        home.display(),
    )
}

/// The project `app`, a daemon, and the lead that a test talks with.
pub(super) struct Talks {
    pub(super) app: App,
    pub(super) lead: LeadKey,
}

impl Talks {
    pub(super) fn new() -> Self {
        Self::with(TOML)
    }

    /// One with this `nook.toml`.
    pub(super) fn with(toml: &str) -> Self {
        let home = TempHome::new();
        write_executable(&home.path().join("agent.sh"), &script(home.path()));
        // The sandbox of Claude Code needs them on Linux, and the script has none.
        fs::create_dir(home.path().join("bin")).unwrap();
        for program in ["bwrap", "socat"] {
            write_executable(&home.path().join("bin").join(program), "#!/bin/sh\n");
        }
        let mut app = App::in_home(home, toml);
        app.scheduler = daemon(&app.nook, app.home.path());
        let lead = lead_of_app();
        let it = Self { app, lead };
        it.has_version("codex-cli 0.180.0");
        it
    }

    /// Lets the script be a program that says this `version`.
    pub(super) fn has_version(&self, version: &str) {
        fs::write(self.app.home.path().join("version"), format!("{version}\n")).unwrap();
    }

    /// The lead of the group `shop`, which has `app` and `api`. Its agent is of the settings for all
    /// projects, and is called `home`. Returns the repository of `api` too, which has no settings.
    pub(super) fn shop() -> (Self, TestRepo) {
        let mut it = Self::new();
        it.at_home("home", "");
        let api = it.adds("api");
        let name = "shop".parse().unwrap();
        let (group, _) = group::add(&it.app.nook, name, &[app(), project("api")]).unwrap();
        it.lead = LeadKey::Group(group.id);
        (it, api)
    }

    /// Writes the settings for all projects: an agent called `name` that is the script, and `more`.
    pub(super) fn at_home(&self, name: &str, more: &str) {
        let home = self.app.home.path();
        let toml = TOML.replace("../../../../../../agent.sh", "SCRIPT");
        let toml = toml.replace("SCRIPT", home.join("agent.sh").to_str().unwrap());
        let toml = toml.replace("\"claude\"", &format!("{name:?}"));
        fs::write(self.app.nook.root().join("nook.toml"), toml + more).unwrap();
    }

    /// Adds a project whose repository has a commit.
    pub(super) fn adds(&self, name: &str) -> TestRepo {
        let repo = TestRepo::init(self.app.home.path().join(name));
        repo.write("readme", format!("{name}\n")).commit("a commit");
        self.app.home.register_project(name, repo.path());
        repo
    }

    /// The directory with everything of all leads.
    pub(super) fn leads(&self) -> PathBuf {
        self.app.nook.root().join("leads")
    }

    /// The copy of the project `name`.
    pub(super) fn copy_of(&self, name: &str) -> PathBuf {
        self.app.nook.lead_copy(&self.lead, &project(name))
    }

    pub(super) fn seat(&self) -> Arc<Seat> {
        self.app.scheduler.0.leads.seat(&self.lead)
    }

    pub(super) fn program(&self) -> Arc<Program> {
        self.seat().program().expect("the program runs")
    }

    pub(super) fn copy(&self) -> PathBuf {
        self.app.nook.lead_copy(&self.lead, &self.app.project)
    }

    pub(super) fn record(&self) -> Record {
        Record::read(&self.app.nook.lead_record(&self.lead)).unwrap()
    }

    /// Starts to talk. Returns what a client gets and the run of the script, which goes on. Its hook
    /// has said nothing yet.
    pub(super) async fn start(&self) -> (Lead, Run) {
        let (ran, runs) = (self.seat().program(), self.runs());
        let lead = self.try_start().await.unwrap();
        let goes_on = ran.is_some_and(|ran| Arc::ptr_eq(&ran, &self.program()));
        let last = if goes_on { runs } else { runs + 1 };
        let run = Run(self.app.home.path().join(format!("run-{last}")));
        // It is made a moment after the program has started.
        until("the script waits", || run.0.join("started").exists()).await;
        (lead, run)
    }

    /// The same, and its hook says that it has started.
    pub(super) async fn start_heard(&self) -> (Lead, Run) {
        let (lead, run) = self.start().await;
        self.hears(&run, Said::Started).await.unwrap();
        (lead, run)
    }

    pub(super) async fn try_start(&self) -> Result<Lead, String> {
        let starts = self.app.scheduler.start_lead(self.lead.clone());
        let started = timeout(DEADLINE, starts).await.expect("it answers");
        started.map_err(|error| crate::error::describe(&error))
    }

    /// How often the script was started.
    pub(super) fn runs(&self) -> usize {
        let of = |number: usize| self.app.home.path().join(format!("run-{number}"));
        (1..=99).take_while(|&number| of(number).exists()).count()
    }

    pub(super) async fn show(&self) -> Lead {
        let shows = self.app.scheduler.show_lead(self.lead.clone());
        timeout(DEADLINE, shows).await.expect("it answers").unwrap()
    }

    /// Attaches a client to the terminal.
    pub(super) async fn attach(&self) -> Attachment {
        let (scheduler, size) = (&self.app.scheduler, TerminalSize::DEFAULT);
        scheduler
            .attach_lead(self.lead.clone(), size)
            .await
            .unwrap()
    }

    /// Waits until everything about the end of the program is recorded.
    pub(super) async fn until_over(&self) {
        until("the program is over", || self.seat().program().is_none()).await;
    }

    /// What Nook answers to the hook of `run` that says `said` in the conversation that Nook has
    /// named.
    pub(super) async fn hears(&self, run: &Run, said: Said) -> Result<Response, String> {
        self.hears_in(run, &run.session(), said).await
    }

    /// The same in the conversation `session`.
    pub(super) async fn hears_in(
        &self,
        run: &Run,
        session: &str,
        said: Said,
    ) -> Result<Response, String> {
        self.hears_text(run, session, None, said).await
    }

    pub(super) async fn hears_text(
        &self,
        run: &Run,
        session: &str,
        text: Option<&str>,
        said: Said,
    ) -> Result<Response, String> {
        let message = Message {
            session: Some(session.to_owned()),
            transcript: Some(self.transcript(session)),
            text: text.map(str::to_owned),
            said,
        };
        let hears = self.app.scheduler.hear(run.secret(), message);
        let answer = timeout(DEADLINE, hears).await.expect("it answers");
        answer.map_err(|error| crate::error::describe(&error))
    }

    /// Lets the hook of `run` say that the person has sent a message, and returns what the lead is
    /// told.
    pub(super) async fn prompts(&self, run: &Run) -> String {
        match self.hears(run, Said::Prompted).await.unwrap() {
            Response::PromptAnswered { text } => text,
            other => panic!("expected a text, got {other:?}"),
        }
    }

    /// The same for a message of which the hook says this `text`.
    pub(super) async fn prompts_with(&self, run: &Run, text: &str) -> String {
        let session = run.session();
        let hears = self.hears_text(run, &session, Some(text), Said::Prompted);
        match hears.await.unwrap() {
            Response::PromptAnswered { text } => text,
            other => panic!("expected a text, got {other:?}"),
        }
    }

    /// The same for the message with which Nook has started `run`.
    pub(super) async fn hears_nook(&self, run: &Run) -> String {
        self.prompts_with(run, &run.told()).await
    }

    /// Lets the hook of `run` say that the turn is over.
    pub(super) async fn ends_turn(&self, run: &Run) {
        let answer = self.hears(run, ENDS).await.unwrap();
        assert_eq!(answer, Response::OperationAnswered(Answer::Allow));
    }

    /// Where the agent keeps the conversation `session`.
    pub(super) fn transcript(&self, session: &str) -> PathBuf {
        self.app.home.path().join(format!("{session}.jsonl"))
    }

    /// Lets the agent remember the conversation `session`.
    pub(super) fn remembers(&self, session: &str) {
        fs::write(self.transcript(session), "{\"type\":\"user\"}\n").unwrap();
    }

    /// The same for Codex, which looks for its ID in the first line.
    pub(super) fn codex_remembers(&self, session: &str) {
        let first = format!("{{\"type\":\"session_meta\",\"id\":\"{session}\"}}\n");
        fs::write(self.transcript(session), first).unwrap();
    }

    /// Has one turn with `run`, so that the lead can go on in this conversation.
    pub(super) async fn has_a_turn(&self, run: &Run) {
        self.remembers(&run.session());
        self.prompts(run).await;
        self.ends_turn(run).await;
    }

    /// The person has broken off the turn of `run`, and the screen has rested since.
    pub(super) async fn is_broken_off(&self, run: &Run) {
        let answer = self.hears(run, Said::Interrupted).await.unwrap();
        assert_eq!(answer, Response::OperationAnswered(Answer::Allow));
        self.program().terminal.watch.in_session(|session, now| {
            let time = Duration::from_mins(1);
            *session = Session::new(now - time, false);
            session.passes(time);
        });
    }

    /// The hook of `run` says that it needs the answer to a question.
    pub(super) async fn asks(&self, run: &Run) {
        let question = Said::Notifies { needs_answer: true };
        let answer = self.hears(run, question).await.unwrap();
        assert_eq!(answer, Response::OperationAnswered(Answer::Allow));
    }

    /// Nothing has happened in the program for this `time`.
    pub(super) fn passes(&self, time: Duration) {
        let watch = &self.program().terminal.watch;
        watch.in_session(|session, _| session.passes(time));
    }

    /// The person sends a message on the terminal, as Nook sees it there.
    pub(super) fn types_message(&self) {
        let watch = &self.program().terminal.watch;
        watch.in_session(|session, now| session.typed(b"go on\r", now));
    }

    /// Kills the daemon: nothing of what it does is done to its end. Its processes go on, as far as
    /// they do without its end of their terminal.
    pub(super) async fn kill_daemon(&self) {
        self.app.scheduler.close().shutdown().await;
    }

    /// Lets the next daemon start, as far as it looks after leads.
    pub(super) async fn start_daemon(&mut self) {
        recover(&self.app.nook).await.unwrap();
        self.app.scheduler = daemon(&self.app.nook, self.app.home.path());
        self.app.scheduler.look_after_leads().await;
    }

    /// Lets a daemon go on whose own program, which starts all others, is another one by now that
    /// does what is in the shell `script`.
    pub(super) fn replaces_nook(&mut self, script: &str) {
        let home = self.app.home.path();
        let nook = home.join("other-nook");
        write_executable(&nook, &format!("#!/bin/sh\n{script}\n"));
        let supervisor = Supervisor::with_program(nook);
        self.app.scheduler = daemon_with(&self.app.nook, home, supervisor);
    }

    /// Ends the daemon in order, as on a SIGTERM.
    pub(super) async fn stop_daemon(&self) {
        let mut running = self.app.scheduler.close();
        self.app.scheduler.supervisor().shutdown().await.unwrap();
        let recorded = async { while running.join_next().await.is_some() {} };
        timeout(DEADLINE, recorded)
            .await
            .expect("the ends are recorded");
    }

    /// The files of the change `number` in the conversation.
    pub(super) fn change(&self, conversation: u32, number: u32) -> PathBuf {
        let changes = self.app.nook.lead_changes(&self.lead, conversation);
        changes.join(number.to_string()).join("files")
    }
}

fn daemon(nook: &NookDir, home: &Path) -> Scheduler {
    daemon_with(nook, home, Supervisor::new())
}

fn daemon_with(nook: &NookDir, home: &Path, supervisor: Supervisor) -> Scheduler {
    // The system can have a real `gh`.
    let path = format!("{}:{}", home.join("bin").display(), system_path());
    let codex = home.join(".codex").display().to_string();
    let environment = [("PATH", path), ("CODEX_HOME", codex)];
    let environment: Environment = environment.into_iter().collect();
    Scheduler::new(nook.clone(), Arc::new(supervisor), environment)
}

/// The name of the project.
pub(super) fn app() -> ProjectName {
    project("app")
}

pub(super) fn project(name: &str) -> ProjectName {
    name.parse().unwrap()
}

/// The lead of the project.
pub(super) fn lead_of_app() -> LeadKey {
    LeadKey::Project(app())
}

/// One start of the script, by its directory.
pub(super) struct Run(pub(super) PathBuf);

impl Run {
    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.0.join(name)).unwrap()
    }

    pub(super) fn args(&self) -> Vec<String> {
        self.read("args").lines().map(str::to_owned).collect()
    }

    /// What a hook tells of the message with which Nook has started it.
    pub(super) fn told(&self) -> String {
        let args = self.args();
        let text = args.iter().find(|it| it.starts_with(FROM_NOOK));
        nook_agent::beginning(text.expect("Nook has started it with a message"))
    }

    /// What follows the option `name` in its arguments.
    pub(super) fn option(&self, name: &str) -> Option<String> {
        let mut args = self.args().into_iter().skip_while(|arg| arg != name);
        args.nth(1)
    }

    /// The ID of the conversation that Nook has given it.
    pub(super) fn session(&self) -> String {
        let new = self.option("--session-id");
        new.or_else(|| self.option("--resume")).unwrap()
    }

    pub(super) fn dir(&self) -> PathBuf {
        self.read("dir").trim_end().into()
    }

    pub(super) fn environment(&self) -> BTreeMap<String, OsString> {
        let env = self.read("env");
        let variables = env.lines().filter_map(|line| line.split_once('='));
        let variables = variables.map(|(name, value)| (name.to_owned(), value.into()));
        variables.collect()
    }

    /// The secret of its hook.
    pub(super) fn secret(&self) -> String {
        let environment = self.environment();
        assert!(environment.contains_key(DIR));
        environment[crate::operation::SECRET]
            .to_str()
            .unwrap()
            .to_owned()
    }

    pub(super) fn pid(&self) -> Pid {
        Pid::from_raw(self.read("pid").trim().parse().unwrap()).unwrap()
    }

    /// Lets it do `command`, and returns the file that is there once that is done.
    pub(super) fn begins(&self, command: &str) -> PathBuf {
        let number = (1..=99).find(|number| !self.0.join(format!("did-{number}")).exists());
        let number: u32 = number.expect("there is a free one");
        let next = self.0.join("next");
        fs::write(&next, format!("{command}\n")).unwrap();
        fs::rename(next, self.0.join(format!("do-{number}"))).unwrap();
        self.0.join(format!("did-{number}"))
    }

    /// Lets it do `command`, and waits until that is done.
    pub(super) async fn does(&self, command: &str) {
        let done = self.begins(command);
        until(command, || done.exists()).await;
    }
}
