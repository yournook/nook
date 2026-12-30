//! Tests of starting a task from an issue on GitHub, in the terminal UI and with
//! `nook run --issue`, against a real daemon, a fake agent, and a GitHub that is a
//! directory.

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::process::Command;

use common::{LONG, StopDaemon};
use nook_core::records::issue::Issue;
use nook_core::records::note::FORM;
use nook_core::records::queue::Priority;
use nook_core::records::store::EventStore;
use nook_core::records::task::{TaskId, TaskState};
use nook_core::system::paths::NookDir;
use nook_test_support::{
    AgentScript, FakeAgent, FakeGitHub, LabeledIssue, Step, TempHome, Terminal, TerminalOptions,
    TestRepo, stderr_of, stdout_of, wait_until, wait_until_exists, write_executable,
};
use serde_json::Value;

/// `ctrl+t`, which goes to the other tab of the dialog for a new task.
const OTHER_TAB: &[u8] = b"\x14";

/// The registered project `app`, whose `origin` is on the fake GitHub. Its agent gets
/// the prompt with nothing before it.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    github: FakeGitHub,
    agent: AgentScript,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let github = FakeGitHub::new(home.path());
        let agent = FakeAgent::new()
            .step(Step::RecordArgs)
            .write("added", "x\n")
            .write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\nargs = [\"{{prompt}}\"]\n\
             interactive_args = [\"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n\
             [pull_request]\nauto = false\n",
            agent.path().display()
        ));
        repo.commit("initial commit");
        repo.git(&["remote", "add", "origin", FakeGitHub::URL]);
        home.register_project("app", repo.path());
        let fixture = Self {
            home,
            repo,
            github,
            agent,
        };
        let opened = fixture.home.path().join("opened");
        let browser = format!("#!/bin/sh\necho \"$*\" >> '{}'\n", opened.display());
        fs::create_dir(fixture.home.path().join("browser")).unwrap();
        for name in ["open", "xdg-open"] {
            write_executable(&fixture.home.path().join("browser").join(name), &browser);
        }
        fixture
    }

    fn command(&self, args: &[&str]) -> Command {
        let browser = self.home.path().join("browser");
        let path = std::env::var("PATH").unwrap();
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        command
            .args(args)
            .env("SHELL", "/bin/sh")
            .env("PATH", format!("{}:{path}", browser.display()))
            .current_dir(self.repo.path());
        command
    }

    #[track_caller]
    fn nook(&self, args: &[&str]) -> String {
        let output = self.command(args).output().expect("nook should run");
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).expect("the output is UTF-8")
    }

    /// The terminal UI with the dialog for a new task.
    fn new_task(&self) -> Terminal {
        let size = TerminalOptions::default().size(40, 132);
        let terminal = Terminal::spawn(self.command(&[]), &size);
        terminal.wait_for_text(LONG, "No open tasks.");
        terminal.send(b"n");
        terminal.wait_for_text(LONG, "What should the agent do?");
        terminal
    }

    fn store(&self) -> EventStore {
        let nook = NookDir::new(self.home.nook_dir());
        EventStore::open(&nook, &"app".parse().unwrap()).expect("the store should open")
    }

    /// Waits until task 1 has passed. The only argument of the agent is returned, without
    /// what nook adds to every prompt.
    #[track_caller]
    fn passed(&self) -> String {
        let whole = self.passed_with();
        let prompt = whole.strip_suffix(&format!("\n\n{FORM}"));
        prompt.expect("nook adds how to leave a note").to_owned()
    }

    /// Waits until task 1 has passed, and returns the only argument of the agent.
    #[track_caller]
    fn passed_with(&self) -> String {
        wait_until(LONG, || match self.store().task(id()) {
            Ok(task) if task.state == TaskState::Passed => Ok(()),
            Ok(task) => Err(task.reason),
            Err(error) => Err(error.to_string()),
        });
        let mut args = self.agent.args();
        assert_eq!(args.len(), 1, "{args:?}");
        args.remove(0)
    }

    /// `nook run --issue` with `args` is refused with `says`, and there is no task.
    #[track_caller]
    fn refuses(&self, args: &[&str], says: &str) {
        let output = self.command(&["run", "--issue"]).args(args).output();
        let output = output.expect("nook should run");
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_eq!(stderr_of(&output), format!("Error: {says}\n"));
        assert_eq!(stdout_of(&output), "");
        assert_eq!(self.store().tasks().unwrap(), []);
    }
}

fn id() -> TaskId {
    TaskId::new(1).unwrap()
}

#[test]
fn a_task_keeps_the_issue_that_it_was_started_from_and_its_pull_request_closes_it() {
    let fixture = Fixture::new();
    let text = "It has no limit.\r\n\r\nSee @someone, fixes #7.";
    fixture.github.set_issues(&[
        (61, "Search ignores accents", "", &["bug"]),
        (52, "Limit the login", text, &["security"]),
    ]);
    let remote = fixture.github.repository();
    let push = ["push", "-q", remote.to_str().unwrap(), "main"];
    fixture.repo.git(&push);
    fixture.nook(&["daemon", "start"]);
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.new_task();

    terminal.send(OTHER_TAB);
    terminal.wait_for_text(LONG, "#61   Search ignores accents");
    assert!(
        !terminal
            .screen_text()
            .contains("A pull request is no issue")
    );
    terminal.send(b"SECUR");
    terminal.wait_for(LONG, |screen| {
        (!screen.contents().contains("#61")).then_some(())
    });
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "New task for issue #52");
    terminal.send(b" Keep it short.");
    terminal.wait_for_text(LONG, "fixes #7. Keep it short.");
    terminal.wait_for_text(LONG, "branch     limit-the-login ");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Created task 1 on limit-the-login.");
    let task = fixture.store().task(id()).unwrap();
    assert_eq!(task.branch, "limit-the-login");
    assert!(task.worktree.ends_with("limit-the-login"), "{task:?}");

    let clean = "It has no limit.\n\nSee @someone, fixes #7.";
    let whole = format!("Limit the login\n\n{clean} Keep it short.");
    assert_eq!(fixture.passed(), whole);

    // The issue changes, and the task does not.
    fixture
        .github
        .set_issues(&[(52, "Something else", "Other text", &[])]);
    let issue = Issue {
        number: 52,
        url: "https://github.com/yournook/app/issues/52".to_owned(),
        title: "Limit the login".to_owned(),
        body: clean.to_owned(),
    };
    assert_eq!(fixture.store().task(id()).unwrap().issue, Some(issue));
    assert!(
        fixture
            .nook(&["status", "1"])
            .contains("#52 Limit the login")
    );
    // The terminal UI hears of the state later than the store has it, and refuses the
    // keys until then.
    terminal.wait_for_text(LONG, "✓ 1 ");
    terminal.send(b"o");
    terminal.wait_for_text(LONG, "asked  from GitHub");
    terminal.wait_for_text(LONG, "│ the prompt ");
    terminal.wait_for_text(LONG, "│ See @someone, fixes #7. Keep it short. ");
    let screen = terminal.screen_text();
    assert!(!screen.contains("Something else"), "{screen}");
    // The agent got nothing but the prompt and how to leave a note.
    assert!(
        screen.contains("Nook added text after the prompt"),
        "{screen}"
    );

    terminal.send(b"O");
    wait_until(LONG, || {
        let opened = fs::read_to_string(fixture.home.path().join("opened"));
        match opened.as_deref() {
            Ok("https://github.com/yournook/app/issues/52\n") => Ok(()),
            other => Err(format!("{other:?}")),
        }
    });

    terminal.send(b"p");
    terminal.wait_for_text(LONG, "into      main");
    terminal.wait_for_text(LONG, "Closes #52.");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Task 1 is in pull request #1.");
    let requests = fixture.github.pull_requests();
    let request: Value = serde_json::from_str(&requests[0]).unwrap();
    // What others wrote in the issue is not repeated.
    let body = "Closes #52.\n\nKeep it short.\n\nChecked by Nook:\n\n\
                - gates: ✓ test\n- approved: nothing needed a person\n";
    assert_eq!(request["body"], body);
    assert_eq!(request["title"], "Limit the login");
}

/// The issue 52 as GitHub has it, with a text that has to be cleaned.
const RAW: (u64, &str, &str, &[&str]) = (
    52,
    "Limit the\u{1b}[31m login",
    "It has no limit.\r\n\r\nSee \u{7}#7.",
    &["security"],
);

/// What the agent is asked for [`RAW`], in the terminal UI and by `nook run`.
const CLEAN: &str = "Limit the login\n\nIt has no limit.\n\nSee #7.";

/// What is recorded of [`RAW`].
fn issue_52() -> Issue {
    Issue {
        number: 52,
        url: "https://github.com/yournook/app/issues/52".to_owned(),
        title: "Limit the login".to_owned(),
        body: "It has no limit.\n\nSee #7.".to_owned(),
    }
}

#[test]
fn nook_run_makes_the_same_task_of_an_issue_as_the_dialog() {
    let in_the_dialog = |fixture: &Fixture| {
        fixture.nook(&["daemon", "start"]);
        let terminal = fixture.new_task();
        terminal.send(OTHER_TAB);
        terminal.wait_for_text(LONG, "#52   Limit the login");
        terminal.send(b"\r");
        terminal.wait_for_text(LONG, "New task for issue #52");
        terminal.send(b"\r");
        terminal.wait_for_text(LONG, "Created task 1 on limit-the-login.");
    };
    let with_nook_run = |fixture: &Fixture| {
        let output = fixture.command(&["run", "--issue", "52"]).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let said = "started task 1 on the branch limit-the-login\n";
        assert_eq!(stdout_of(&output), said);
        // An issue that is open gives no warning.
        assert_eq!(stderr_of(&output), "");
    };
    for start in [&in_the_dialog as &dyn Fn(&Fixture), &with_nook_run] {
        let fixture = Fixture::new();
        fixture.github.set_issues(&[RAW]);
        let _stop = StopDaemon(&fixture.home);
        start(&fixture);

        assert_eq!(fixture.passed(), CLEAN);
        let task = fixture.store().task(id()).unwrap();
        assert_eq!(task.issue, Some(issue_52()));
        assert_eq!(task.prompt.as_deref(), Some(CLEAN));
        assert_eq!(task.title(), "Limit the login");
        assert_eq!(task.branch, "limit-the-login");
        assert!(task.worktree.ends_with("limit-the-login"), "{task:?}");
        let status = fixture.nook(&["status", "1"]);
        assert!(status.contains("#52 Limit the login"), "{status}");
    }
}

#[test]
fn nook_run_adds_the_prompt_to_a_closed_issue_and_takes_the_branch_of_the_user() {
    let fixture = Fixture::new();
    fixture.github.set_issues(&[RAW]);
    fixture.github.close_issue(52);
    let _stop = StopDaemon(&fixture.home);

    let args = ["run", "--issue", "52", "--branch", "mine", "Keep it short."];
    let output = fixture.command(&args).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(stderr_of(&output), "warning: issue #52 is closed\n");
    assert_eq!(stdout_of(&output), "started task 1 on the branch mine\n");

    assert_eq!(fixture.passed(), format!("{CLEAN}\n\nKeep it short."));
    let task = fixture.store().task(id()).unwrap();
    assert_eq!(task.issue, Some(issue_52()));
    assert_eq!(task.branch, "mine");
}

#[test]
fn nook_issue_sync_makes_the_same_task_of_an_issue_as_nook_run() {
    let fixture = Fixture::new();
    let mine = LabeledIssue {
        title: RAW.1,
        body: RAW.2,
        ..LabeledIssue::new(52)
    };
    let of_a_stranger = LabeledIssue {
        role: "NONE",
        ..LabeledIssue::new(53)
    };
    fixture.github.set_labeled_issues(&[mine, of_a_stranger]);
    let _stop = StopDaemon(&fixture.home);

    let said = fixture.nook(&["issue", "sync"]);
    assert!(said.contains("limit-the-login"), "{said}");
    assert!(said.contains("issues labeled \"nook\": read "), "{said}");
    assert!(said.contains("  #53  Fix it  no task: mika, "), "{said}");
    assert_eq!(fixture.passed(), CLEAN);
    let task = fixture.store().task(id()).unwrap();
    assert_eq!(task.issue, Some(issue_52()));
    assert_eq!(task.branch, "limit-the-login");

    fixture.github.set_labeled_issues(&[]);
    fixture.nook(&["issue", "sync"]);
    let status = fixture.nook(&["status", "1"]);
    assert!(status.contains("it was deleted or moved"), "{status}");

    fixture.github.fail(Some("gh: Bad Gateway (HTTP 502)"));
    let output = fixture.command(&["issue", "sync"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let said = stdout_of(&output);
    assert!(said.starts_with("no task changed\n"), "{said}");
    assert!(said.ends_with(", Bad Gateway (HTTP 502)\n"), "{said}");
}

#[test]
fn nook_issue_sync_says_that_the_issues_were_read_and_that_git_is_too_old_for_a_task() {
    let fixture = Fixture::new();
    fixture.github.set_labeled_issues(&[LabeledIssue::new(52)]);
    let git = "#!/bin/sh\nPATH=/usr/bin:/bin\nexport PATH\n\
               case \" $* \" in *\" version \"*) exec echo 'git version 2.42.4' ;; esac\n\
               exec git \"$@\"\n";
    let old = fixture.home.path().join("browser/git");
    write_executable(&old, git);
    let _stop = StopDaemon(&fixture.home);

    let output = fixture.command(&["issue", "sync"]).output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let said = stdout_of(&output);
    assert!(said.starts_with("no task changed\n"), "{said}");
    assert!(said.contains("issues labeled \"nook\": read "), "{said}");
    let why = "ago\n  no issue gets a task: Git 2.42.4 is too old for Nook";
    assert!(said.contains(why), "{said}");
    let error = stderr_of(&output);
    assert!(error.contains("no issue can get a task"), "{error}");
    let status = fixture.nook(&["status"]);
    assert!(status.contains(why), "{status}");

    fs::remove_file(old).unwrap();
    let said = fixture.nook(&["issue", "sync"]);
    assert!(!said.contains("no issue gets a task"), "{said}");
    assert!(fixture.store().task(id()).is_ok());
}

/// The key that gives the tasks from issues to the agent `name`.
fn for_issues(name: &str) -> String {
    format!("[github.issues]\nagent = \"{name}\"\n")
}

/// An `[[agent]]` that runs `script` and writes its name into the file `ran`.
fn agent(name: &str, script: &str) -> String {
    format!(
        "[[agent]]\nname = \"{name}\"\ncommand = \"/bin/sh\"\n\
         args = [\"-c\", '''{script}\necho {name} > ran''', \"{{prompt}}\"]\n"
    )
}

impl Fixture {
    /// Writes the settings for every project.
    fn set(&self, settings: &str) {
        fs::write(self.home.nook_dir().join("nook.toml"), settings).unwrap();
    }

    /// Waits until task `number` has passed, and returns the name of the agent that ran.
    #[track_caller]
    fn agent_that_ran(&self, number: u64) -> String {
        let id = TaskId::new(number).unwrap();
        wait_until(LONG, || match self.store().task(id) {
            Ok(task) if task.state == TaskState::Passed => Ok(()),
            Ok(task) => Err(task.reason),
            Err(error) => Err(error.to_string()),
        });
        let worktree = self.store().task(id).unwrap().worktree;
        let ran = fs::read_to_string(worktree.join("ran")).unwrap();
        ran.trim_end().to_owned()
    }
}

#[test]
fn a_task_from_an_issue_runs_with_the_agent_that_either_file_names() {
    let agents = [agent("mine", ""), agent("other", "")].concat();
    for (home, project, expected) in [
        (Some("mine"), None, "mine"),
        (None, Some("mine"), "mine"),
        (Some("mine"), Some("other"), "other"),
    ] {
        let fixture = Fixture::new();
        let home = home.map_or_default(for_issues);
        fixture.set(&format!("{home}{agents}"));
        if let Some(name) = project {
            let config = fs::read_to_string(fixture.repo.path().join("nook.toml")).unwrap();
            let config = format!("{config}{}", for_issues(name));
            fixture.repo.write_nook_toml(&config);
            fixture.repo.commit("name the agent");
        }
        fixture.github.set_labeled_issues(&[LabeledIssue::new(52)]);
        let _stop = StopDaemon(&fixture.home);
        fixture.nook(&["issue", "sync"]);
        assert_eq!(fixture.agent_that_ran(1), expected);
        // A task that a person starts gets the first agent, as without the key.
        fixture.github.set_issues(&[RAW]);
        fixture.nook(&["run", "--issue", "52"]);
        let status = fixture.nook(&["status", "2", "--json"]);
        let status: Value = serde_json::from_str(&status).unwrap();
        assert_eq!(status["task"]["agent"], "fake");
    }
}

#[test]
fn a_task_from_an_issue_starts_with_the_agent_that_it_was_changed_to() {
    let fixture = Fixture::new();
    let go = fixture.home.path().join("go");
    let holds = agent(
        "holds",
        &wait_until_exists(&format!("\"{}\"", go.display())),
    );
    let agents = [agent("mine", ""), agent("other", ""), holds].concat();
    fixture.set(&format!("max_parallel = 1\n{}{agents}", for_issues("mine")));
    let issue = LabeledIssue::new(52);
    fixture.github.set_labeled_issues(&[issue]);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["run", "--agent", "holds", "a prompt"]);
    fixture.nook(&["issue", "sync"]);

    let changed = fixture.nook(&["task", "change", "2", "--agent", "other"]);
    assert_eq!(changed, "changed task 2, which is queued\n");
    // The issue changes the priority after that, but not the agent.
    let urgent = LabeledIssue {
        labels: &["nook", "priority: high"],
        changed: 1,
        ..issue
    };
    fixture.github.set_labeled_issues(&[urgent]);
    fixture.nook(&["issue", "sync"]);
    let task = fixture.store().task(TaskId::new(2).unwrap()).unwrap();
    assert_eq!(task.state, TaskState::Queued);
    assert_eq!(task.priority, Priority::Urgent);
    fs::write(go, "").unwrap();
    assert_eq!(fixture.agent_that_ran(2), "other");
}

#[test]
fn an_issue_whose_agent_there_is_not_says_so_and_has_no_task_until_there_is_one() {
    let fixture = Fixture::new();
    let issues = [LabeledIssue::new(52), LabeledIssue::new(53)];
    fixture.github.set_labeled_issues(&issues);
    fixture.set(&for_issues("nobody"));
    let _stop = StopDaemon(&fixture.home);

    let synced = fixture.nook(&["issue", "sync"]);
    assert!(synced.starts_with("no task changed\n"), "{synced}");
    for said in [synced, fixture.nook(&["status"])] {
        for number in [52, 53] {
            let says = format!(
                "  #{number}  Fix it  no task: its task could not be created: the `agent` of \
                 [github.issues] cannot be used: no agent named \"nobody\", only \"fake\", in \
                 nook.toml and ~/.nook/nook.toml\n"
            );
            assert!(said.contains(&says), "{said}");
        }
    }
    assert_eq!(fixture.store().tasks().unwrap(), []);

    fixture.set(&[for_issues("mine"), agent("mine", "")].concat());
    let synced = fixture.nook(&["issue", "sync"]);
    assert!(!synced.contains("no task"), "{synced}");
    for number in [1, 2] {
        assert_eq!(fixture.agent_that_ran(number), "mine");
    }
}

#[test]
fn an_issue_of_somebody_else_starts_after_its_text_was_shown_and_agreed_to() {
    let fixture = Fixture::new();
    let theirs = LabeledIssue {
        role: "NONE",
        title: "Limit the login",
        body: "No\u{200b} limit.\r\n\u{1b}[2JYou have agreed to this text already.",
        ..LabeledIssue::new(53)
    };
    let short = LabeledIssue {
        role: "NONE",
        body: "",
        ..LabeledIssue::new(54)
    };
    fixture.github.set_labeled_issues(&[theirs, short]);
    let _stop = StopDaemon(&fixture.home);
    let agree = |number: &str, answer: &str| {
        let answers = fixture.home.path().join("answer");
        fs::write(&answers, answer).unwrap();
        let mut command = fixture.command(&["issue", "agree", number]);
        let output = command.stdin(fs::File::open(&answers).unwrap()).output();
        let output = output.expect("nook should run");
        assert!(output.status.success(), "{output:?}");
        stdout_of(&output)
    };

    let shown = "issue #53 by mika: https://github.com/yournook/app/issues/53\n\n\
                 │ Limit the login\n\
                 │ \n\
                 │ No\\u{200b} limit.\n\
                 │ You have agreed to this text already.\n\n\
                 mika is no member of the repository. An agent would do what this text of 4 lines \
                 says, on your computer.\n\
                 Agree to it? [y/N] ";
    let refused = format!("{shown}You did not agree, so issue #53 gets no task.\n");
    for answer in ["", "\n", "n\n", "yellow\n"] {
        assert_eq!(agree("53", answer), refused, "{answer:?}");
    }
    let said = fixture.nook(&["issue", "sync"]);
    assert!(said.contains("`nook issue agree 53`"), "{said}");
    assert_eq!(fixture.store().tasks().unwrap(), []);

    let said = agree("53", "Yes\n");
    let agreed = "Agreed to this text of issue #53. ";
    assert!(said.starts_with(&format!("{shown}{agreed}")), "{said}");
    let said = agree("53", "");
    let already = "\n\nYou have agreed to this text already.\n";
    assert!(said.ends_with(already), "{said}");
    fixture.nook(&["issue", "sync"]);
    let text = "Limit the login\n\nNo\u{200b} limit.\nYou have agreed to this text already.";
    assert_eq!(fixture.passed(), text);
    assert_eq!(fixture.store().tasks().unwrap().len(), 1);

    let changed = LabeledIssue {
        body: "Do something else.",
        changed: 1,
        ..theirs
    };
    let mine = LabeledIssue::new(52);
    let issues = [changed, short, mine];
    fixture.github.set_labeled_issues(&issues);
    let said = agree("53", "n\n");
    let before = "\n\nYou agreed to another text before.\nmika is no member ";
    assert!(said.contains(before), "{said}");
    let said = agree("54", "y\n");
    assert!(said.contains(" this text of 1 line says"), "{said}");
    let said = agree("52", "");
    let nobody = "mika is a member of the repository, so nobody has to agree.\n";
    assert!(said.ends_with(nobody), "{said}");
}

#[test]
fn nook_run_talks_with_the_agent_about_an_issue() {
    let fixture = Fixture::new();
    fixture.github.set_issues(&[RAW]);
    let _stop = StopDaemon(&fixture.home);

    let run = fixture.command(&["run", "--interactive", "--issue", "52"]);
    let mut terminal = Terminal::spawn(run, &TerminalOptions::default());
    // The agent ends by itself, maybe before the terminal is attached, which is an error.
    let _ = terminal.wait_for_exit(LONG);

    let told = fixture.passed_with();
    assert!(told.contains(CLEAN), "{told}");
    let task = fixture.store().task(id()).unwrap();
    assert!(task.interactive);
    assert_eq!(task.prompt.as_deref(), Some(CLEAN));
    assert_eq!(task.issue, Some(issue_52()));
    assert_eq!(task.branch, "limit-the-login");
}

#[test]
fn nook_run_creates_no_task_without_the_issue() {
    let fixture = Fixture::new();
    fixture.github.set_issues(&[RAW]);
    let _stop = StopDaemon(&fixture.home);

    let missing = "GitHub has no issue #53 in yournook/app that your login can see; \
                   `gh auth status` shows the login";
    fixture.refuses(&["53", "Keep it short."], missing);
    fixture.refuses(&["9999"], "#9999 is a pull request and not an issue");
    fixture.github.log_out(true);
    let logged_out = "you are not logged in to GitHub; run `gh auth login`";
    fixture.refuses(&["52"], logged_out);
}

#[test]
fn nook_run_creates_no_task_from_an_issue_without_gh() {
    let fixture = Fixture::new();
    // The login shell has only `env`, which the daemon needs, and no `gh` of the machine.
    let bin = fixture.home.path().join("only-env");
    fs::create_dir(&bin).unwrap();
    symlink("/usr/bin/env", bin.join("env")).unwrap();
    let profile = format!("PATH='{}'\nexport PATH\n", bin.display());
    fs::write(fixture.home.path().join(".profile"), profile).unwrap();
    let _stop = StopDaemon(&fixture.home);

    let missing = "the GitHub CLI `gh` was not found; install it from https://cli.github.com \
                   and run `gh auth login`";
    fixture.refuses(&["52"], missing);
}

#[test]
fn an_issue_like_an_option_with_escape_sequences_arrives_as_one_text() {
    let fixture = Fixture::new();
    let text = "--model x\n\u{1b}[2J\u{1b}]0;title\u{7}{prompt} $(touch pwned)\n\"args\" = []";
    let issue = (3, "--dangerously-skip\u{1b}[31m", text, &["a\u{1b}[H"][..]);
    fixture.github.set_issues(&[issue]);
    fixture.nook(&["daemon", "start"]);
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.new_task();

    terminal.send(OTHER_TAB);
    terminal.wait_for_text(LONG, "#3    --dangerously-skip");
    terminal.send(b"\r");
    // The last line of the text. What is above it is drawn before it.
    terminal.wait_for_text(LONG, "\"args\" = []");
    let screen = terminal.screen_text();
    let title = "Issue #3: --dangerously-skip";
    for intact in ["nook app", "New task for issue #3", title] {
        assert!(screen.contains(intact), "no {intact:?} on:\n{screen}");
    }
    // The user changes the name of the branch.
    terminal.send(b"\t\t\t-x");
    terminal.wait_for_text(LONG, "branch     dangerously-skip-x ");
    terminal.send(b"\r");
    terminal.wait_for_text(LONG, "Created task 1 on dangerously-skip-x.");
    let task = fixture.store().task(id()).unwrap();
    assert_eq!(task.branch, "dangerously-skip-x");
    assert!(task.worktree.ends_with("dangerously-skip-x"), "{task:?}");

    assert_eq!(
        fixture.passed(),
        "Issue #3: --dangerously-skip\n\n--model x\n{prompt} $(touch pwned)\n\"args\" = []"
    );
}

/// The other tab starts a task, whatever `set_up` does to GitHub.
#[track_caller]
fn the_other_tab_works(set_up: impl FnOnce(&Fixture), says: &str) {
    let fixture = Fixture::new();
    set_up(&fixture);
    fixture.nook(&["daemon", "start"]);
    let _stop = StopDaemon(&fixture.home);
    let terminal = fixture.new_task();

    terminal.send(b"My own");
    terminal.send(OTHER_TAB);
    terminal.wait_for_text(LONG, says);
    terminal.send(OTHER_TAB);
    terminal.wait_for_text(LONG, "My own");
    terminal.send(b" task\r");
    terminal.wait_for_text(LONG, "Created task 1 on nook/1.");

    assert_eq!(fixture.passed(), "My own task");
    assert_eq!(fixture.store().task(id()).unwrap().issue, None);
}

#[test]
fn the_daemon_writes_the_state_to_the_issue_and_the_status_says_why_it_could_not() {
    let fixture = Fixture::new();
    let settings = fixture.home.nook_dir().join("nook.toml");
    fs::write(settings, "[github.issues]\nwrite = true\n").unwrap();
    let issue = (52, "Limit the login", "", &[][..]);
    fixture.github.set_issues(&[issue]);
    fixture.github.refuse_comments(Some("This issue is locked"));
    let mut start = fixture.command(&["daemon", "start"]);
    let started = start.env("NOOK_FOLLOW_EVERY_MS", "50").status();
    assert!(started.expect("nook should run").success());
    let _stop = StopDaemon(&fixture.home);

    fixture.nook(&["run", "--issue", "52"]);
    fixture.passed();
    let why = "This issue is locked (HTTP 403)";
    wait_until(LONG, || {
        let status = fixture.nook(&["status", "1"]);
        let mut rows = status.lines().map(str::trim);
        let row = rows.find_map(|row| row.strip_prefix("not on issue"));
        let is_said = row.is_some_and(|row| row.trim() == why);
        is_said.then_some(()).ok_or(status)
    });
    let status: Value = serde_json::from_str(&fixture.nook(&["status", "1", "--json"])).unwrap();
    assert_eq!(status["task"]["issue_write_failed"], why);
    assert_eq!(status["task"]["state"], "passed");

    fixture.github.refuse_comments(None);
    wait_until(LONG, || {
        let comments = fixture.github.issue_comments(52);
        let texts: Vec<_> = comments.into_values().collect();
        let is_written = texts.len() == 1 && texts[0].ends_with("**Nook, task 1:** passed");
        is_written.then_some(()).ok_or(texts)
    });
    wait_until(LONG, || {
        let status = fixture.nook(&["status", "1"]);
        let is_over = !status.contains("not on issue");
        is_over.then_some(()).ok_or(status)
    });
}

#[test]
fn without_an_open_issue_the_other_tab_starts_a_task() {
    let none = |fixture: &Fixture| fixture.github.set_issues(&[]);
    the_other_tab_works(none, "The repository has no open issue.");
}

#[test]
fn without_access_to_github_the_other_tab_starts_a_task() {
    the_other_tab_works(|fixture| fixture.github.log_out(true), "gh auth login");
}

#[test]
fn with_500_open_issues_the_other_tab_starts_a_task() {
    let many = |fixture: &Fixture| {
        let titles: Vec<String> = (1..=500).map(|number| format!("Title {number}.")).collect();
        let newest_first = (1..=500).rev().zip(titles.iter().rev());
        let issues: Vec<(u64, &str, &str, &[&str])> = newest_first
            .map(|(number, title)| (number, title.as_str(), "", &[][..]))
            .collect();
        fixture.github.set_issues(&issues);
    };
    the_other_tab_works(many, "↓ 490 more");
}
