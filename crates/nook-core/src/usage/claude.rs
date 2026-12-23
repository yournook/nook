//! Asking Claude Code how much of its plan is used.
//!
//! `claude -p /usage` calls no model and costs nothing. The shape of its answer is
//! experimental, so everything that is not as expected makes the usage unavailable, and
//! no number is ever guessed.

use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::task::spawn_blocking;
use tokio::time::timeout;

use super::{Finding, Limit, LimitKind, NEAR, Report};
use crate::Error;
use crate::config::load_project;
use crate::environment::Environment;
use crate::error::{describe, describe_exit};
use crate::paths::NookDir;
use crate::project::Registry;
use crate::spawn::spawn;
use crate::supervisor::{KillOnDrop, ProcessGroup};
use crate::text::plain;

/// How long an answer may take. It usually takes 2 to 5 seconds, but more than 40 on a
/// busy machine. Nobody waits for it in front of the screen.
const TIMEOUT: Duration = Duration::from_mins(2);

/// The name of the program, which says that an agent is Claude Code.
const PROGRAM: &str = "claude";

/// Safe mode starts no hooks and no plugins of the user, but keeps the login.
const ARGS: [&str; 8] = [
    "-p",
    "/usage",
    "--output-format",
    "stream-json",
    "--verbose",
    "--safe-mode",
    "--strict-mcp-config",
    "--no-session-persistence",
];

/// The most bytes that are read of each output.
const OUTPUT_LIMIT: u64 = 4 * 1024 * 1024;

/// The most characters of a text of Claude Code that are shown.
const TEXT_LIMIT: usize = 200;

const CHANGED: &str = "The answer of Claude Code has a form that this version of nook \
                       does not know.";
const NO_PLAN: &str = "Claude Code reports no limits. That takes a login with a plan, not an API \
                       key, and a recent version of Claude Code.";
const NOT_FOUND_OUT: &str = "Claude Code could not get the limits of the plan.";

/// Asks the Claude Code that the agents of the user run.
#[derive(Debug)]
pub(crate) struct Claude {
    pub(crate) nook: NookDir,
    /// The one that the `[env]` of a project is applied to.
    pub(crate) environment: Environment,
}

impl Claude {
    /// Finds out the usage, and calls `begins` if there is a Claude Code to ask. If this
    /// is dropped, what it started is killed.
    pub(crate) async fn ask(&self, begins: impl FnOnce()) -> Finding {
        self.ask_within(TIMEOUT, begins).await
    }

    async fn ask_within(&self, limit: Duration, begins: impl FnOnce()) -> Finding {
        let (nook, environment) = (self.nook.clone(), self.environment.clone());
        let found = spawn_blocking(move || find(&nook, &environment)).await;
        let result = match found {
            Ok(Ok(None)) => return Finding::NotUsed,
            Ok(Ok(Some((program, environment)))) => {
                begins();
                run(&program, &environment, self.nook.root(), limit)
                    .await
                    .and_then(|output| read(&output))
            }
            Ok(Err(error)) => Err(describe(&error)),
            Err(error) => Err(error.to_string()),
        };
        match result {
            Ok(report) => Finding::Reported(report),
            Err(reason) => {
                tracing::info!(reason, "the usage of Claude Code is unavailable");
                Finding::Unavailable {
                    reason,
                    earlier: None,
                }
            }
        }
    }
}

/// The first agent of any project that runs Claude Code: its program, and the
/// environment that it gets. A project whose settings cannot be read has none.
fn find(nook: &NookDir, environment: &Environment) -> Result<Option<(String, Environment)>, Error> {
    let projects = Registry::load(nook)?.in_order_added();
    Ok(projects.into_iter().find_map(|project| {
        let (_, loaded) = load_project(nook, &project.name).ok()?;
        let mut agents = loaded.config.agents.into_iter();
        let agent = agents.find(|agent| is_claude(&agent.command))?;
        Some((
            agent.command,
            environment.with_overrides(&loaded.config.env),
        ))
    }))
}

/// Whether `command` is Claude Code. A path in the worktree of a task means nothing
/// outside of it, so that is not asked.
fn is_claude(command: &str) -> bool {
    let path = Path::new(command);
    path.file_name().is_some_and(|name| name == PROGRAM)
        && (path.is_absolute() || command == PROGRAM)
}

/// Runs `program` in `dir` and returns its output, or why there is none. No process of
/// it is left then.
async fn run(
    program: &str,
    environment: &Environment,
    dir: &Path,
    limit: Duration,
) -> Result<Vec<u8>, String> {
    let mut command = std::process::Command::new(program);
    environment
        .apply_alone(&mut command)
        .args(ARGS)
        // An update in the background would be killed in the middle.
        .env("DISABLE_AUTOUPDATER", "1")
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut command = Command::from(command);
    command.process_group(0).kill_on_drop(true);
    let mut child =
        spawn(&mut command).map_err(|error| format!("{program} could not be started: {error}"))?;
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
        tracing::warn!(%error, "could not stop Claude Code");
    }
    match ended {
        Ok(Ok((status, stdout, _))) if status.success() => Ok(stdout),
        Ok(Ok((status, _, stderr))) => Err(failure(status, &stderr)),
        Ok(Err(error)) => Err(format!(
            "The answer of Claude Code could not be read: {error}"
        )),
        Err(_) => Err(format!("Claude Code did not answer within {limit:?}.")),
    }
}

async fn read_all(output: Option<impl AsyncRead + Unpin>) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if let Some(output) = output {
        output.take(OUTPUT_LIMIT).read_to_end(&mut bytes).await?;
    }
    Ok(bytes)
}

/// Why it failed, with the last line that it printed about it.
fn failure(status: ExitStatus, stderr: &[u8]) -> String {
    let stderr = plain(&String::from_utf8_lossy(stderr));
    let last = stderr
        .lines()
        .rev()
        .map(one_line)
        .find(|line| !line.is_empty());
    let ended = describe_exit(status);
    match last {
        Some(last) => format!("Claude Code {ended}: {last}"),
        None => format!("Claude Code {ended}."),
    }
}

/// `text` in one line, without control characters, and not too long.
fn one_line(text: &str) -> String {
    let text = plain(text);
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    line.chars().take(TEXT_LIMIT).collect()
}

/// The `limits` of a report.
#[derive(Debug, Deserialize)]
struct Row {
    kind: String,
    percent: f64,
    resets_at: Option<jiff::Timestamp>,
    scope: Option<Scope>,
    severity: Option<String>,
    is_active: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct Scope {
    model: Option<Named>,
    surface: Option<Named>,
}

#[derive(Debug, Deserialize)]
struct Named {
    display_name: String,
}

#[derive(Debug, Deserialize)]
struct Credits {
    is_enabled: bool,
}

/// The report in `output`, which has a JSON value in each line, or why there is none.
fn read(output: &[u8]) -> Result<Report, String> {
    let mut has_answered = false;
    for line in output.split(|&byte| byte == b'\n') {
        let Ok(line) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if let Some(report) = line.get("usage_report").filter(|report| !report.is_null()) {
            return report_of(report);
        }
        has_answered |= line
            .get("local_command")
            .is_some_and(|name| name == "usage");
    }
    Err(if has_answered { NO_PLAN } else { CHANGED }.to_owned())
}

fn report_of(report: &Value) -> Result<Report, String> {
    let rate_limits = report.get("rate_limits").ok_or(CHANGED)?;
    if rate_limits.is_null() {
        return Err(NOT_FOUND_OUT.to_owned());
    }
    let rows = rate_limits.get("limits").ok_or(CHANGED)?;
    let rows = Option::<Vec<Row>>::deserialize(rows).map_err(|_| CHANGED)?;
    let credits = match rate_limits.get("extra_usage") {
        Some(credits) => Option::<Credits>::deserialize(credits).map_err(|_| CHANGED)?,
        None => None,
    };
    let limits = rows.unwrap_or_default().into_iter().map(limit_of);
    let limits = limits.collect::<Option<Vec<_>>>().ok_or(CHANGED)?;
    if limits.is_empty() && credits.is_none() {
        return Err(NO_PLAN.to_owned());
    }
    Ok(Report {
        limits,
        credits: credits.map(|credits| credits.is_enabled),
    })
}

/// The limit of a row, or `None` if its share is not one.
fn limit_of(row: Row) -> Option<Limit> {
    if !(0.0..=f64::from(u16::MAX)).contains(&row.percent) {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it is in the range"
    )]
    let percent = row.percent.round() as u32;
    let (kind, name) = match row.kind.as_str() {
        "session" => (LimitKind::FiveHours, "5 hours".to_owned()),
        "weekly_all" => (LimitKind::Week, "week".to_owned()),
        "weekly_scoped" => (LimitKind::Other, "week".to_owned()),
        other => (LimitKind::Other, one_line(&other.replace('_', " "))),
    };
    let scope = row.scope.and_then(|scope| scope.model.or(scope.surface));
    let name = match scope {
        Some(scope) => format!("{name} ({})", one_line(&scope.display_name)),
        None => name,
    };
    Some(Limit {
        kind,
        name,
        percent,
        resets_at: row.resets_at.map(Into::into),
        is_active: row.is_active.unwrap_or(false),
        is_near: percent >= NEAR || row.severity.is_some_and(|severity| severity != "normal"),
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::time::{Duration, Instant, UNIX_EPOCH};

    use nook_test_support::{
        TempHome, TestRepo, live_processes_in_group, run_until_stopped, test_is_there, wait_until,
        wait_until_exists, write_executable,
    };
    use serde_json::{Value, json};
    use tokio::task::spawn_blocking;
    use tokio::time::{advance, pause, resume};

    use super::{ARGS, CHANGED, Claude, NO_PLAN, NOT_FOUND_OUT, is_claude, read};
    use crate::environment::Environment;
    use crate::paths::NookDir;
    use crate::usage::{Finding, Limit, LimitKind, Report};

    const LONG: Duration = Duration::from_secs(30);

    /// What Claude Code 2.1.353 answered, without what is not about the limits.
    const RECORDED: &str = include_str!("../../tests/fixtures/claude-usage.jsonl");

    fn limit(kind: LimitKind, name: &str, percent: u32, resets_at: u64, is_active: bool) -> Limit {
        Limit {
            kind,
            name: name.to_owned(),
            percent,
            resets_at: Some(UNIX_EPOCH + Duration::from_secs(resets_at)),
            is_active,
            is_near: false,
        }
    }

    fn recorded() -> Report {
        Report {
            limits: vec![
                limit(LimitKind::FiveHours, "5 hours", 35, 1_797_765_000, false),
                limit(LimitKind::Week, "week", 52, 1_797_865_200, true),
                limit(LimitKind::Other, "week (Fable)", 0, 1_797_865_200, false),
            ],
            credits: Some(false),
        }
    }

    /// Reads an answer with these `rate_limits`.
    fn with_limits(rate_limits: &Value) -> Result<Report, String> {
        read_report(&json!({ "rate_limits": rate_limits }))
    }

    fn read_report(report: &Value) -> Result<Report, String> {
        let line = json!({ "type": "assistant", "usage_report": report });
        read(format!("{{\"type\":\"system\"}}\n{line}\n").as_bytes())
    }

    fn row(change: &Value) -> Value {
        let mut row = json!({
            "kind": "session", "group": "session", "percent": 5,
            "resets_at": "2026-12-20T20:10:00+09:00", "scope": null,
            "severity": "normal", "is_active": false,
        });
        for (key, value) in change.as_object().unwrap() {
            row[key] = value.clone();
        }
        row
    }

    fn one(change: &Value) -> Limit {
        let report = with_limits(&json!({ "limits": [row(change)] })).unwrap();
        report.limits[0].clone()
    }

    #[test]
    fn the_recorded_answer_has_every_row_in_its_order() {
        assert_eq!(read(RECORDED.as_bytes()), Ok(recorded()));
    }

    #[test]
    fn a_row_that_nook_does_not_know_keeps_its_name_without_control_characters() {
        let unknown = one(&json!({
            "kind": "monthly_\u{1b}[31mall\u{7}",
            "scope": { "model": null, "surface": { "display_name": "\u{1b}]0;x\u{7}Web\n\u{9b}" } },
        }));
        assert_eq!(unknown.kind, LimitKind::Other);
        assert_eq!(unknown.name, "monthly all (Web)");
    }

    #[test]
    fn a_limit_is_near_from_80_percent_on_or_if_the_report_says_so() {
        assert!(!one(&json!({ "percent": 79 })).is_near);
        assert!(one(&json!({ "percent": 80 })).is_near);
        assert!(one(&json!({ "percent": 10, "severity": "warning" })).is_near);
        let old = one(&json!({ "severity": null, "is_active": null, "resets_at": null }));
        assert!(!old.is_near && !old.is_active);
        assert_eq!(old.resets_at, None);
    }

    #[test]
    fn an_answer_without_limits_is_no_report() {
        let without = r#"{"type":"result","local_command":"usage","result":"Estimated cost"}"#;
        assert_eq!(read(without.as_bytes()), Err(NO_PLAN.to_owned()));
        assert_eq!(
            read_report(&json!({ "rate_limits": null })),
            Err(NOT_FOUND_OUT.to_owned())
        );
        for rows in [json!(null), json!([])] {
            let limits = json!({ "limits": rows, "extra_usage": null });
            assert_eq!(with_limits(&limits), Err(NO_PLAN.to_owned()));
        }
    }

    #[test]
    fn a_changed_shape_is_never_read_as_a_number() {
        let rows = [
            json!({ "percent": null }),
            json!({ "percent": "5" }),
            json!({ "percent": -1 }),
            json!({ "percent": 1e300 }),
            json!({ "kind": 5 }),
            json!({ "resets_at": "soon" }),
        ];
        for change in rows {
            let limits = json!({ "limits": [row(&json!({})), row(&change)] });
            assert_eq!(with_limits(&limits), Err(CHANGED.to_owned()), "{change}");
        }
        for limits in [json!({}), json!({ "limits": {} }), json!([]), json!(5)] {
            assert_eq!(with_limits(&limits), Err(CHANGED.to_owned()), "{limits}");
        }
        assert_eq!(read_report(&json!({})), Err(CHANGED.to_owned()));
        for output in ["", "5% used", "{}", "[1]\n"] {
            assert_eq!(read(output.as_bytes()), Err(CHANGED.to_owned()), "{output}");
        }
    }

    #[test]
    fn the_program_says_whether_an_agent_is_claude_code() {
        for command in ["claude", "/opt/bin/claude"] {
            assert!(is_claude(command), "{command}");
        }
        for command in [
            "codex",
            "bin/claude",
            "./claude",
            "/opt/claude/run",
            "claude2",
            "",
        ] {
            assert!(!is_claude(command), "{command}");
        }
    }

    /// A home with the project `app`, whose agent has the name `codex` and runs the
    /// `claude` in the home.
    struct Fixture {
        home: TempHome,
        repo: TestRepo,
        claude: Claude,
    }

    impl Fixture {
        /// `script` is what the `claude` does, if there is one.
        fn new(script: Option<&str>) -> Self {
            let home = TempHome::new();
            let program = home.path().join("claude");
            if let Some(script) = script {
                let dir = home.path().display();
                let text = format!("#!/bin/sh\nhome='{dir}'\necho $$ > \"$home/pid\"\n{script}\n");
                write_executable(&program, &text);
            }
            Self::with_agent(home, &program.display().to_string())
        }

        fn with_agent(home: TempHome, command: &str) -> Self {
            let repo = TestRepo::init(home.path().join("repo"));
            repo.write_nook_toml(&format!(
                "[[agent]]\nname = \"codex\"\ncommand = \"{command}\"\nargs = [\"{{prompt}}\"]\n\
                 [[gate]]\nname = \"test\"\ncommand = \"true\"\n[env]\nFROM_PROJECT = \"yes\"\n"
            ));
            repo.commit("initial commit");
            home.register_project("app", repo.path());
            let path = std::env::var("PATH").unwrap();
            let claude = Claude {
                nook: NookDir::new(home.nook_dir()),
                environment: Environment::from_iter([("PATH", path)]),
            };
            Self { home, repo, claude }
        }

        fn written(&self, name: &str) -> String {
            fs::read_to_string(self.home.path().join(name)).unwrap()
        }

        /// The ID of the process group of the `claude`.
        fn group(&self) -> u32 {
            group_in(&self.home.path().join("pid"))
        }

        /// Waits until the `claude` runs.
        async fn started(&self) {
            let pid = self.home.path().join("pid");
            spawn_blocking(move || group_in(&pid)).await.unwrap();
        }

        /// Lets the clock that measures the limit jump by `time` once the `claude` runs.
        async fn jump(&self, time: Duration) {
            self.started().await;
            pause();
            advance(time).await;
            resume();
        }

        async fn reason(&self, limit: Duration) -> String {
            match self.claude.ask_within(limit, || {}).await {
                Finding::Unavailable { reason, .. } => reason,
                other => panic!("{other:?}"),
            }
        }
    }

    /// The ID that a `claude` writes into the file `pid` when it starts.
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
    async fn it_runs_outside_of_the_repository_with_the_flags_that_leave_nothing_behind() {
        let script = format!(
            "pwd -P > \"$home/cwd\"\nprintf '%s\\n' \"$@\" > \"$home/args\"\n\
             echo \"$FROM_PROJECT\" > \"$home/env\"\ntouch made-here\n{} > /dev/null 2>&1 &\n{}",
            run_until_stopped(),
            answering()
        );
        let fixture = Fixture::new(Some(&script));

        let mut has_begun = false;
        let finding = fixture.claude.ask(|| has_begun = true).await;

        assert!(has_begun);
        assert_eq!(finding, Finding::Reported(recorded()));
        assert_eq!(live_processes_in_group(fixture.group()), [0_u32; 0]);
        let cwd = fixture.written("cwd");
        let nook = fs::canonicalize(fixture.home.nook_dir()).unwrap();
        assert_eq!(Path::new(cwd.trim()), nook);
        assert_eq!(fixture.written("args").lines().collect::<Vec<_>>(), ARGS);
        assert_eq!(fixture.written("env"), "yes\n");
        assert_eq!(fixture.repo.git(&["status", "--porcelain"]), "");
    }

    #[tokio::test]
    async fn without_an_agent_that_runs_claude_code_nothing_is_asked() {
        let fixture = Fixture::with_agent(TempHome::new(), "codex");
        let never = || panic!("nothing is asked");
        assert_eq!(fixture.claude.ask(never).await, Finding::NotUsed);

        let home = TempHome::new();
        let claude = Claude {
            nook: NookDir::new(home.nook_dir()),
            environment: Environment::default(),
        };
        let finding = claude.ask(never).await;
        assert_eq!(finding, Finding::NotUsed, "there is no project");
    }

    #[tokio::test]
    async fn a_failure_says_why_in_one_clean_line() {
        let failing = Fixture::new(Some(
            "echo first >&2; printf '\\033[31mNot \\007logged in\\033[0m\\n\\n' >&2; exit 3",
        ));
        assert_eq!(
            failing.reason(LONG).await,
            "Claude Code exited with code 3: Not logged in"
        );
        let silent = Fixture::new(Some("exit 1"));
        assert_eq!(silent.reason(LONG).await, "Claude Code exited with code 1.");
        let missing = Fixture::new(None).reason(LONG).await;
        assert!(
            missing.contains("/claude could not be started"),
            "{missing}"
        );
    }

    #[tokio::test]
    async fn an_answer_that_takes_longer_than_a_minute_still_counts() {
        let script = format!("{}\n{}", wait_until_exists("\"$home/go\""), answering());
        let fixture = Fixture::new(Some(&script));

        let time_passes = async {
            fixture.jump(Duration::from_secs(70)).await;
            fs::write(fixture.home.path().join("go"), "").unwrap();
        };
        let (finding, ()) = tokio::join!(fixture.claude.ask(|| {}), time_passes);

        assert_eq!(finding, Finding::Reported(recorded()));
    }

    #[tokio::test]
    async fn one_that_never_ends_is_stopped_with_its_children() {
        let script = format!("trap '' TERM\n{} &\nwait", run_until_stopped());
        let fixture = Fixture::new(Some(&script));
        let began = Instant::now();

        let (reason, ()) = tokio::join!(fixture.reason(LONG), fixture.jump(LONG));

        assert_eq!(reason, "Claude Code did not answer within 30s.");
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
            finding = fixture.claude.ask(|| {}) => panic!("{finding:?}"),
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
