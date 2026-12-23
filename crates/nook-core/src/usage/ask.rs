//! Asking an agent how much of its plan is used.
//!
//! What it is asked, and what its answer means, is up to the adapter of its kind.

use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use nook_agent::UsageQuery;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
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

/// The most bytes that are read of each output.
const OUTPUT_LIMIT: u64 = 4 * 1024 * 1024;

/// Asks the first agent of the user that can tell its usage.
#[derive(Debug)]
pub(crate) struct Asker {
    pub(crate) nook: NookDir,
    /// The one that the `[env]` of a project is applied to.
    pub(crate) environment: Environment,
}

impl Asker {
    /// Finds out the usage, and calls `begins` if there is an agent to ask. If this
    /// is dropped, what it started is killed.
    pub(crate) async fn ask(&self, begins: impl FnOnce()) -> Finding {
        self.ask_within(TIMEOUT, begins).await
    }

    async fn ask_within(&self, limit: Duration, begins: impl FnOnce()) -> Finding {
        let (nook, environment) = (self.nook.clone(), self.environment.clone());
        let found = spawn_blocking(move || find(&nook, &environment)).await;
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
                tracing::info!(reason, "the usage is unavailable");
                Finding::Unavailable {
                    reason,
                    earlier: None,
                }
            }
        }
    }
}

/// The question for the first agent of any project that can tell its usage. A project whose
/// settings cannot be read has none.
fn find(nook: &NookDir, environment: &Environment) -> Result<Option<Question>, Error> {
    let projects = Registry::load(nook)?.in_order_added();
    Ok(projects.into_iter().find_map(|project| {
        let (_, loaded) = load_project(nook, &project.name).ok()?;
        let environment = environment.with_overrides(&loaded.config.env);
        let mut agents = loaded.config.agents.iter();
        agents.find_map(|agent| Question::to(agent, &environment))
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
    /// The question to `agent`, if it can tell its usage. Until the first release, an agent
    /// without a kind is asked as the one that it probably is.
    fn to(agent: &Agent, environment: &Environment) -> Option<Self> {
        let kind = agent.probable_kind()?;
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
        self.environment
            .apply_alone(&mut command)
            .args(self.query.args)
            .envs(self.query.env.iter().copied())
            .current_dir(dir)
            .stdin(Stdio::null())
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
        let ended = timeout(limit, async {
            let (stdout, stderr) = tokio::try_join!(read_all(stdout), read_all(stderr))?;
            Ok::<_, std::io::Error>((child.wait().await?, stdout, stderr))
        })
        .await;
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
            Ok(Err(error)) => Err(format!("The answer of {title} could not be read: {error}")),
            Err(_) => Err(format!("{title} did not answer within {limit:?}.")),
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

    use nook_agent::Kind;
    use nook_test_support::{
        OTHER_AGENT, TempHome, TestRepo, live_processes_in_group, run_until_stopped, test_is_there,
        wait_until, wait_until_exists, write_executable,
    };
    use tokio::io::repeat;
    use tokio::task::spawn_blocking;
    use tokio::time::{advance, pause, resume};

    use super::{Asker, Question, read_all};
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

    fn kind_line() -> String {
        format!("kind = \"{}\"", Kind::of_template().name())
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

        /// Waits until the agent runs.
        async fn started(&self) {
            let pid = self.home.path().join("pid");
            spawn_blocking(move || group_in(&pid)).await.unwrap();
        }

        /// Lets the clock that measures the limit jump by `time` once the agent runs.
        async fn jump(&self, time: Duration) {
            self.started().await;
            pause();
            advance(time).await;
            resume();
        }

        async fn reason(&self, limit: Duration) -> String {
            match self.asker.ask_within(limit, || {}).await {
                Finding::Unavailable { reason, .. } => reason,
                other => panic!("{other:?}"),
            }
        }
    }

    /// The ID that an agent writes into the file `pid` when it starts.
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
        let finding = fixture.asker.ask(|| has_begun = true).await;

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
        let kind = kind_line();
        let finding = wrapper(&kind).asker.ask(|| {}).await;
        assert_eq!(finding, Finding::Reported(recorded()));

        let never = || panic!("nothing is asked");
        assert_eq!(wrapper("").asker.ask(never).await, Finding::NotUsed);
    }

    #[tokio::test]
    async fn without_an_agent_that_can_be_asked_nothing_is_asked() {
        let never = || panic!("nothing is asked");
        for (command, kind) in [("codex", ""), ("./tools/agent", &kind_line())] {
            let fixture = Fixture::with_agent(TempHome::new(), command, kind);
            let finding = fixture.asker.ask(never).await;
            assert_eq!(finding, Finding::NotUsed, "{command}");
        }

        let home = TempHome::new();
        let asker = Asker {
            nook: NookDir::new(home.nook_dir()),
            environment: Environment::default(),
        };
        let finding = asker.ask(never).await;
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
        agent.kind = Some(Kind::new(&OTHER_AGENT));

        let question = Question::to(&agent, &Environment::default()).unwrap();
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
            failing.reason(LONG).await,
            format!("{title} exited with code 3: Not logged in")
        );
        let missing = Fixture::new(None).reason(LONG).await;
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
            fixture.jump(Duration::from_secs(70)).await;
            fs::write(fixture.home.path().join("go"), "").unwrap();
        };
        let (finding, ()) = tokio::join!(fixture.asker.ask(|| {}), time_passes);

        assert_eq!(finding, Finding::Reported(recorded()));
    }

    #[tokio::test]
    async fn one_that_never_ends_is_stopped_with_its_children() {
        let script = format!("trap '' TERM\n{} &\nwait", run_until_stopped());
        let fixture = Fixture::new(Some(&script));
        let began = Instant::now();

        let (reason, ()) = tokio::join!(fixture.reason(LONG), fixture.jump(LONG));

        let title = Kind::of_template().title();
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
            finding = fixture.asker.ask(|| {}) => panic!("{finding:?}"),
            () = fixture.started() => {}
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
