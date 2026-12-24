//! Asking an agent how much of its plan is used.
//!
//! What it is asked, and what its answer means, is up to the adapter of its kind.

use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use nook_agent::{Dialog, Kind, Step, UsageQuery};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::task::spawn_blocking;
use tokio::time::timeout;

use super::{Finding, Report};
use crate::Error;
use crate::config::{Agent, load_project};
use crate::environment::Environment;
use crate::error::{describe, describe_exit};
use crate::paths::NookDir;
use crate::project::Registry;
use crate::spawn::spawn;
use crate::supervisor::{KillOnDrop, ProcessGroup};
use crate::text::{plain, short_line};

/// How long an answer may take. It usually takes 2 to 5 seconds, but more than 40 on a
/// busy machine. Nobody waits for it in front of the screen.
const TIMEOUT: Duration = Duration::from_mins(2);

/// How long an agent that has answered in a [`Dialog`] may take to end by itself. It may be
/// writing something down, such as a new login, which a kill would cut off.
const GOODBYE: Duration = Duration::from_secs(10);

/// The most bytes that are read of each output.
const OUTPUT_LIMIT: u64 = 4 * 1024 * 1024;

/// Asks the first agent of a kind that the user has.
#[derive(Debug, Clone)]
pub(crate) struct Asker {
    pub(crate) nook: NookDir,
    /// The one that the `[env]` of a project is applied to.
    pub(crate) environment: Environment,
}

impl Asker {
    /// Finds out the usage of `kind`, and calls `begins` if there is an agent to ask. If this
    /// is dropped, what it started is killed.
    pub(crate) async fn ask(&self, kind: Kind, begins: impl FnOnce()) -> Finding {
        self.ask_within(TIMEOUT, kind, begins).await
    }

    async fn ask_within(&self, limit: Duration, kind: Kind, begins: impl FnOnce()) -> Finding {
        let (nook, environment) = (self.nook.clone(), self.environment.clone());
        let found = spawn_blocking(move || find(kind, &nook, &environment)).await;
        let result = match found {
            Ok(Ok(None)) => return Finding::NotUsed,
            Ok(Ok(Some(question))) => {
                begins();
                question.ask(self.nook.root(), limit).await
            }
            Ok(Err(error)) => Err(describe(&error)),
            Err(error) => Err(error.to_string()),
        };
        match result {
            Ok(report) => Finding::Reported(report),
            Err(reason) => {
                tracing::info!(kind = kind.name(), reason, "the usage is unavailable");
                Finding::Unavailable {
                    reason,
                    earlier: None,
                }
            }
        }
    }
}

/// The question for the first agent of `kind` in any project. A project whose settings cannot
/// be read has none.
fn find(kind: Kind, nook: &NookDir, environment: &Environment) -> Result<Option<Question>, Error> {
    let projects = Registry::load(nook)?.in_order_added();
    Ok(projects.into_iter().find_map(|project| {
        let (_, loaded) = load_project(nook, &project.name).ok()?;
        let environment = environment.with_overrides(&loaded.config.env);
        let mut agents = loaded.config.agents.iter();
        agents.find_map(|agent| Question::to(agent, kind, &environment))
    }))
}

/// What an agent is asked.
#[derive(Debug)]
struct Question {
    /// What people call the agent.
    title: &'static str,
    program: String,
    /// The environment that the agent gets for a task.
    environment: Environment,
    query: UsageQuery,
}

impl Question {
    /// The question to `agent`, if it is of this `kind`, which can tell its usage. Until the
    /// first release, an agent without a kind is asked too, but only if it probably is of the
    /// one that was asked before there were kinds.
    fn to(agent: &Agent, kind: Kind, environment: &Environment) -> Option<Self> {
        let says_so = agent.kind.is_some() || kind == Kind::of_template();
        if !says_so || agent.probable_kind() != Some(kind) {
            return None;
        }
        let program = &agent.command;
        // A path in the worktree of a task means nothing outside of it.
        if program.contains('/') && !Path::new(program).is_absolute() {
            return None;
        }
        Some(Self {
            title: kind.title(),
            program: program.clone(),
            environment: environment.clone(),
            query: kind.usage()?,
        })
    }

    /// Runs the agent in `dir` and reads its answer, or says why there is none. No process
    /// of it is left then.
    async fn ask(&self, dir: &Path, limit: Duration) -> Result<Report, String> {
        let Self { title, program, .. } = self;
        let mut command = std::process::Command::new(program);
        let dialog = self.query.dialog;
        self.environment
            .apply_alone(&mut command)
            .args(self.query.args)
            .envs(self.query.env.iter().copied())
            .current_dir(dir)
            .stdin(dialog.map_or_else(Stdio::null, |_| Stdio::piped()))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut command = Command::from(command);
        command.process_group(0).kill_on_drop(true);
        let mut child = spawn(&mut command)
            .map_err(|error| format!("{program} could not be started: {error}"))?;
        let group = child
            .id()
            .and_then(ProcessGroup::orphan)
            .map(KillOnDrop::new);
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let stdin = child.stdin.take();
        let ended = timeout(limit, async {
            let stdout = async {
                match (dialog, stdin, stdout) {
                    (Some(dialog), Some(stdin), Some(stdout)) => {
                        converse(dialog, stdin, stdout).await
                    }
                    (_, _, stdout) => Ok(read_all(stdout).await?),
                }
            };
            let stderr = async { Ok(read_all(stderr).await?) };
            let (stdout, stderr) = tokio::try_join!(stdout, stderr)?;
            Ok((child.wait().await?, stdout, stderr))
        })
        .await;
        if let Ok(Err(Early::Answered(_))) = ended {
            // It ends with its input, which is closed now. If it does not, it is killed below.
            let _ = timeout(GOODBYE, child.wait()).await;
        }
        // Without this, nobody would reap a process that timed out.
        drop(child);
        if let Some(group) = group
            && let Err(error) = group.kill().await
        {
            tracing::warn!(%error, "could not stop the agent that was asked for its usage");
        }
        match ended {
            Ok(Ok((status, stdout, _))) if status.success() => (self.query.read)(&stdout),
            Ok(Ok((status, _, stderr))) => Err(failure(title, status, &stderr)),
            Ok(Err(Early::Answered(stdout))) => (self.query.read)(&stdout),
            Ok(Err(Early::Failed(error))) => {
                Err(format!("The answer of {title} could not be read: {error}"))
            }
            Err(_) => Err(format!("{title} did not answer within {limit:?}.")),
        }
    }
}

/// Why nobody listens until an agent ends.
#[derive(Debug)]
enum Early {
    /// It has said all that it was asked for, which is this.
    Answered(Vec<u8>),
    Failed(std::io::Error),
}

impl From<std::io::Error> for Early {
    fn from(error: std::io::Error) -> Self {
        Self::Failed(error)
    }
}

/// Talks with an agent as `dialog` says. Returns what it has printed if it ends before the
/// dialog does.
async fn converse(
    dialog: Dialog,
    mut stdin: ChildStdin,
    stdout: impl AsyncRead + Unpin,
) -> Result<Vec<u8>, Early> {
    let mut stdout = BufReader::new(stdout.take(OUTPUT_LIMIT));
    let mut output = Vec::new();
    let mut text = Some(dialog.opening);
    loop {
        if let Some(text) = text.take() {
            // It fails if the agent has ended. Its output and exit code say why.
            let _ = stdin.write_all(text.as_bytes()).await;
        }
        let start = output.len();
        if stdout.read_until(b'\n', &mut output).await? == 0 {
            return Ok(output);
        }
        match (dialog.next)(&output[start..]) {
            Step::Wait => {}
            Step::Say(next) => text = Some(next),
            Step::End => return Err(Early::Answered(output)),
        }
    }
}

async fn read_all(output: Option<impl AsyncRead + Unpin>) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if let Some(output) = output {
        output.take(OUTPUT_LIMIT).read_to_end(&mut bytes).await?;
    }
    Ok(bytes)
}

/// Why the agent failed, with the last line that it printed about it.
fn failure(title: &str, status: ExitStatus, stderr: &[u8]) -> String {
    let stderr = plain(&String::from_utf8_lossy(stderr));
    let last = stderr
        .lines()
        .rev()
        .map(short_line)
        .find(|line| !line.is_empty());
    let ended = describe_exit(status);
    match last {
        Some(last) => format!("{title} {ended}: {last}"),
        None => format!("{title} {ended}."),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::time::{Duration, Instant};

    use nook_agent::{Kind, Step};
    use nook_test_support::{
        OTHER_AGENT, TempHome, TestRepo, live_processes_in_group, run_until_stopped, test_is_there,
        wait_until, wait_until_exists, write_executable,
    };
    use tokio::io::repeat;
    use tokio::task::spawn_blocking;
    use tokio::time::{advance, pause, resume};

    use super::{Asker, GOODBYE, Question, read_all};
    use crate::config::{Config, ConfigFile, Settings};
    use crate::environment::Environment;
    use crate::paths::NookDir;
    use crate::usage::{Finding, Report};

    const LONG: Duration = Duration::from_secs(30);

    /// The answer of the kind that `nook init` writes, which its adapter can read.
    const RECORDED: &str = include_str!("../../tests/fixtures/claude-usage.jsonl");

    /// A home with the project `app`, whose agent has the name `main` and runs `program` in
    /// the home.
    struct Fixture {
        home: TempHome,
        repo: TestRepo,
        asker: Asker,
    }

    /// The name of the program that has a kind without saying so.
    fn known_program() -> &'static str {
        Kind::of_template().program()
    }

    /// The kind that is asked in a [`Dialog`](nook_agent::Dialog).
    fn codex() -> Kind {
        "codex".parse().unwrap()
    }

    fn kind_line(kind: Kind) -> String {
        format!("kind = \"{}\"", kind.name())
    }

    fn recorded() -> Report {
        let query = Kind::of_template().usage().unwrap();
        (query.read)(RECORDED.as_bytes()).unwrap()
    }

    impl Fixture {
        /// `script` is what the agent does, if there is one. It has no `kind`.
        fn new(script: Option<&str>) -> Self {
            Self::with_program(known_program(), "", script)
        }

        /// The agent runs `program` and also has the line `kind`.
        fn with_program(program: &str, kind: &str, script: Option<&str>) -> Self {
            let home = TempHome::new();
            let path = home.path().join(program);
            if let Some(script) = script {
                let dir = home.path().display();
                let text = format!("#!/bin/sh\nhome='{dir}'\necho $$ > \"$home/pid\"\n{script}\n");
                write_executable(&path, &text);
            }
            Self::with_agent(home, &path.display().to_string(), kind)
        }

        fn with_agent(home: TempHome, command: &str, kind: &str) -> Self {
            let repo = TestRepo::init(home.path().join("repo"));
            repo.write_nook_toml(&format!(
                "[[agent]]\nname = \"main\"\n{kind}\ncommand = \"{command}\"\n\
                 args = [\"{{prompt}}\"]\n\
                 [[gate]]\nname = \"test\"\ncommand = \"true\"\n[env]\nFROM_PROJECT = \"yes\"\n"
            ));
            repo.commit("initial commit");
            home.register_project("app", repo.path());
            let path = std::env::var("PATH").unwrap();
            let asker = Asker {
                nook: NookDir::new(home.nook_dir()),
                environment: Environment::from_iter([("PATH", path)]),
            };
            Self { home, repo, asker }
        }

        fn written(&self, name: &str) -> String {
            fs::read_to_string(self.home.path().join(name)).unwrap()
        }

        /// The ID of the process group of the agent.
        fn group(&self) -> u32 {
            group_in(&self.home.path().join("pid"))
        }

        /// The agent has the kind `codex` and runs `script`.
        fn codex(script: &str) -> Self {
            Self::with_program("wrapper", &kind_line(codex()), Some(script))
        }

        /// What came of asking for the usage of the kind that `nook init` writes.
        async fn ask(&self, begins: impl FnOnce()) -> Finding {
            self.asker.ask(Kind::of_template(), begins).await
        }

        /// Waits until the agent has written its ID into the file `name`. It writes `pid`
        /// when it starts.
        async fn has_written(&self, name: &str) {
            let file = self.home.path().join(name);
            spawn_blocking(move || group_in(&file)).await.unwrap();
        }

        /// Lets the clock that measures the limits jump by `time` once the agent has written
        /// the file `name`.
        async fn jump(&self, time: Duration, name: &str) {
            self.has_written(name).await;
            pause();
            advance(time).await;
            resume();
        }

        async fn reason(&self, kind: Kind) -> String {
            match self.asker.ask_within(LONG, kind, || {}).await {
                Finding::Unavailable { reason, .. } => reason,
                other => panic!("{other:?}"),
            }
        }
    }

    /// The ID of an agent, which it writes into the file `pid`.
    fn group_in(pid: &Path) -> u32 {
        wait_until(LONG, || {
            let text = fs::read_to_string(pid).unwrap_or_default();
            text.trim().parse::<u32>()
        })
    }

    fn answering() -> String {
        format!("cat <<'END'\n{RECORDED}END")
    }

    #[tokio::test]
    async fn it_runs_outside_of_the_repository_with_what_its_adapter_says() {
        let script = format!(
            "pwd -P > \"$home/cwd\"\nprintf '%s\\n' \"$@\" > \"$home/args\"\n\
             env > \"$home/env\"\ntouch made-here\n{} > /dev/null 2>&1 &\n{}",
            run_until_stopped(),
            answering()
        );
        let fixture = Fixture::new(Some(&script));

        let mut has_begun = false;
        let finding = fixture.ask(|| has_begun = true).await;

        assert!(has_begun);
        assert_eq!(finding, Finding::Reported(recorded()));
        assert_eq!(live_processes_in_group(fixture.group()), [0_u32; 0]);
        let cwd = fixture.written("cwd");
        let nook = fs::canonicalize(fixture.home.nook_dir()).unwrap();
        assert_eq!(Path::new(cwd.trim()), nook);
        let query = Kind::of_template().usage().unwrap();
        assert_eq!(
            fixture.written("args").lines().collect::<Vec<_>>(),
            query.args
        );
        let env = fixture.written("env");
        let added = { query.env.iter() }.map(|(name, value)| format!("{name}={value}"));
        for variable in added.chain(["FROM_PROJECT=yes".to_owned()]) {
            assert!(env.lines().any(|line| line == variable), "{env}");
        }
        assert_eq!(fixture.repo.git(&["status", "--porcelain"]), "");
    }

    #[tokio::test]
    async fn a_wrapper_is_asked_only_if_it_has_a_kind() {
        let wrapper = |kind| Fixture::with_program("wrapper", kind, Some(&answering()));
        let kind = kind_line(Kind::of_template());
        let finding = wrapper(&kind).ask(|| {}).await;
        assert_eq!(finding, Finding::Reported(recorded()));

        let never = || panic!("nothing is asked");
        assert_eq!(wrapper("").ask(never).await, Finding::NotUsed);
    }

    /// Answers like `codex app-server`, writes down what it is asked, and then waits for the
    /// end of its input.
    const TALKING: &str = "read -r hello\necho \"$hello\" > \"$home/asked\"\n\
        echo '{\"id\":1,\"result\":{}}'\n\
        read -r ready\nread -r question\n\
        printf '%s\\n' \"$ready\" \"$question\" >> \"$home/asked\"\n\
        echo '{\"id\":2,\"result\":{\"rateLimits\":{\"primary\":{\"usedPercent\":41}}}}'\n\
        cat > /dev/null\n";

    #[tokio::test]
    async fn codex_answers_in_a_dialog_and_may_tidy_up_after_it() {
        let script = format!("{TALKING}echo tidy > \"$home/left\"\nexit 1");
        let fixture = Fixture::codex(&script);

        let mut has_begun = false;
        let finding = fixture.asker.ask(codex(), || has_begun = true).await;

        assert!(has_begun);
        let Finding::Reported(report) = finding else {
            panic!("{finding:?}");
        };
        assert_eq!(report.limits[0].percent, 41);
        assert_eq!(fixture.written("left"), "tidy\n");
        let dialog = codex().usage().unwrap().dialog.unwrap();
        let Step::Say(question) = (dialog.next)(b"{\"id\":1,\"result\":{}}") else {
            panic!("it asks nothing");
        };
        let expected = format!("{}{question}", dialog.opening);
        assert_eq!(fixture.written("asked"), expected);
    }

    #[tokio::test]
    async fn codex_that_goes_on_after_its_answer_is_stopped() {
        let closed = format!("echo $$ > \"$home/closed\"\n{}", run_until_stopped());
        let fixture = Fixture::codex(&format!("{TALKING}{closed}"));

        let asking = fixture.asker.ask(codex(), || {});
        let (finding, ()) = tokio::join!(asking, fixture.jump(GOODBYE, "closed"));

        assert!(matches!(finding, Finding::Reported(_)), "{finding:?}");
        assert_eq!(live_processes_in_group(fixture.group()), [0_u32; 0]);
    }

    #[tokio::test]
    async fn codex_without_an_answer_says_why() {
        let silent = Fixture::codex(&format!("read -r hello\n{}", run_until_stopped()));
        let (reason, ()) = tokio::join!(silent.reason(codex()), silent.jump(LONG, "pid"));
        assert_eq!(reason, "Codex did not answer within 30s.");
        assert_eq!(live_processes_in_group(silent.group()), [0_u32; 0]);

        for (script, expected) in [
            (
                "echo 'unknown command' >&2; exit 2",
                "Codex exited with code 2: unknown command",
            ),
            (
                "read -r hello; echo '{\"id\":1,\"error\":{\"message\":\"no\"}}'; cat",
                "Codex reports no limits: no",
            ),
            (
                "exit 0",
                "The answer of Codex has a form that this version of nook does not know.",
            ),
        ] {
            assert_eq!(Fixture::codex(script).reason(codex()).await, expected);
        }
    }

    #[tokio::test]
    async fn each_kind_is_asked_only_for_its_own_usage() {
        let never = || panic!("nothing is asked");
        let fixture = Fixture::codex("exit 1");
        assert_eq!(fixture.ask(never).await, Finding::NotUsed);
        // Without a `kind`, nobody knows whether it is Codex.
        for command in ["codex", known_program()] {
            let fixture = Fixture::with_agent(TempHome::new(), command, "");
            let finding = fixture.asker.ask(codex(), never).await;
            assert_eq!(finding, Finding::NotUsed, "{command}");
        }
    }

    #[tokio::test]
    async fn without_an_agent_that_can_be_asked_nothing_is_asked() {
        let never = || panic!("nothing is asked");
        let kind = kind_line(Kind::of_template());
        for (command, kind) in [("codex", ""), ("./tools/agent", &kind)] {
            let fixture = Fixture::with_agent(TempHome::new(), command, kind);
            let finding = fixture.ask(never).await;
            assert_eq!(finding, Finding::NotUsed, "{command}");
        }

        let home = TempHome::new();
        let asker = Asker {
            nook: NookDir::new(home.nook_dir()),
            environment: Environment::default(),
        };
        let finding = asker.ask(Kind::of_template(), never).await;
        assert_eq!(finding, Finding::NotUsed, "there is no project");
    }

    #[tokio::test]
    async fn an_agent_of_another_kind_is_asked_in_its_own_way() {
        let home = TempHome::new();
        let program = home.path().join("other");
        write_executable(&program, "#!/bin/sh\necho \"$1 $OTHER_QUIET 7\"\n");
        let text = format!(
            "[[agent]]\nname = \"a\"\ncommand = \"{}\"",
            program.display()
        );
        let settings = Settings::parse(ConfigFile::Home, &text).unwrap();
        let mut agent = Config::merge(settings, Settings::default())
            .agents
            .remove(0);
        let kind = Kind::new(&OTHER_AGENT);
        agent.kind = Some(kind);

        let question = Question::to(&agent, kind, &Environment::default()).unwrap();
        let report = question.ask(home.path(), LONG).await.unwrap();
        assert_eq!(report.limits[0].percent, 7);

        write_executable(&program, "#!/bin/sh\nexit 1\n");
        let reason = question.ask(home.path(), LONG).await.unwrap_err();
        assert_eq!(reason, "The Other Agent exited with code 1.");
    }

    #[tokio::test]
    async fn a_failure_says_why_in_one_clean_line() {
        let title = Kind::of_template().title();
        let failing = Fixture::new(Some(
            "echo first >&2; printf '\\033[31mNot \\007logged in\\033[0m\\n\\n' >&2; exit 3",
        ));
        assert_eq!(
            failing.reason(Kind::of_template()).await,
            format!("{title} exited with code 3: Not logged in")
        );
        let missing = Fixture::new(None).reason(Kind::of_template()).await;
        let expected = format!("/{} could not be started", known_program());
        assert!(missing.contains(&expected), "{missing}");
    }

    #[tokio::test]
    async fn an_output_without_an_end_is_cut_off_after_4_mib() {
        let output = read_all(Some(repeat(b'x'))).await.unwrap();
        assert_eq!(output.len(), 4_194_304);
    }

    #[tokio::test]
    async fn an_answer_that_takes_longer_than_a_minute_still_counts() {
        let script = format!("{}\n{}", wait_until_exists("\"$home/go\""), answering());
        let fixture = Fixture::new(Some(&script));

        let time_passes = async {
            fixture.jump(Duration::from_secs(70), "pid").await;
            fs::write(fixture.home.path().join("go"), "").unwrap();
        };
        let (finding, ()) = tokio::join!(fixture.ask(|| {}), time_passes);

        assert_eq!(finding, Finding::Reported(recorded()));
    }

    #[tokio::test]
    async fn one_that_never_ends_is_stopped_with_its_children() {
        let script = format!("trap '' TERM\n{} &\nwait", run_until_stopped());
        let fixture = Fixture::new(Some(&script));
        let began = Instant::now();

        let kind = Kind::of_template();
        let (reason, ()) = tokio::join!(fixture.reason(kind), fixture.jump(LONG, "pid"));

        let title = kind.title();
        assert_eq!(reason, format!("{title} did not answer within 30s."));
        assert!(began.elapsed() < LONG);
        assert_eq!(live_processes_in_group(fixture.group()), [0_u32; 0]);
    }

    #[tokio::test]
    async fn one_that_nobody_waits_for_anymore_is_stopped_while_it_starts_children() {
        // It starts children all the time, so the kill comes while it starts one.
        let script = format!(
            "while {test_is_there}; do {} & done",
            run_until_stopped(),
            test_is_there = test_is_there()
        );
        let fixture = Fixture::new(Some(&script));

        tokio::select! {
            finding = fixture.ask(|| {}) => panic!("{finding:?}"),
            () = fixture.has_written("pid") => {}
        }

        let group = fixture.group();
        // Not on the thread of the runtime, which has to go on killing.
        spawn_blocking(move || {
            wait_until(LONG, || match live_processes_in_group(group) {
                left if left.is_empty() => Ok(()),
                left => Err(left),
            });
        })
        .await
        .unwrap();
    }
}
