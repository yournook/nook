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
use crate::run::account::Accounts;
use crate::run::usage::{Finding, Report};
use crate::system::environment::Environment;
use crate::system::paths::NookDir;

const LONG: Duration = Duration::from_secs(30);

/// The answer of the kind that `nook init` writes, which its adapter can read.
const RECORDED: &str = include_str!("../../../../tests/fixtures/claude-usage.jsonl");

/// A home with the project `app`, whose agent has the name `main` and runs `program` in
/// the home.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    asker: Asker,
}

fn asker(home: &TempHome, environment: Environment) -> Asker {
    let nook = NookDir::new(home.nook_dir());
    let accounts = Accounts::new(nook.clone(), environment);
    Asker { nook, accounts }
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
        let asker = asker(&home, Environment::from_iter([("PATH", path)]));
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
        match self.asker.ask_within(LONG, kind.into(), || {}).await {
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
    let asker = asker(&home, Environment::default());
    let finding = asker.ask(Kind::of_template(), never).await;
    assert_eq!(finding, Finding::NotUsed, "there is no project");
}

#[tokio::test]
async fn an_agent_of_another_kind_is_asked_in_its_own_way() {
    let home = TempHome::new();
    let program = home.path().join("other");
    write_executable(&program, "#!/bin/sh\necho \"$1 $OTHER_QUIET 7\"\n");
    let kind = Kind::new(&OTHER_AGENT);

    let command = program.display().to_string();
    let question = Question::to(command, kind, Environment::default()).unwrap();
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
