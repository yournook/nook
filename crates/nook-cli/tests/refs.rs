//! Tests of telling a branch that a person changed while a task ran from one that the agent
//! changed (#348), with fake agents that tell Nook what they do.

mod common;

use std::fs;
use std::path::Path;

use common::{LONG, StopDaemon};
use nook_test_support::{
    Cli, FakeCli, TempHome, TestRepo, git, stdout_of, wait_until, wait_until_exists,
};
use serde_json::{Value, json};

const NOOK: &str = env!("CARGO_BIN_EXE_nook");

const BY_THE_AGENT: &str = "probably by the agent, which ran something that can do this";
const BY_A_PERSON: &str = "probably by you or another program, because Nook heard of nothing that \
                           the agent ran to do this";
const UNKNOWN: &str =
    "by the agent, by you, or by another program: Nook does not know what the agent ran";

/// The registered project `app`, whose `main` is also on the remote `origin`. The agent `fake`
/// tells Nook what it does, and `plain` is the same program without its kind.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
    /// Another clone, from which somebody pushes to `origin`.
    colleague: TestRepo,
    agent: FakeCli,
}

impl Fixture {
    fn new() -> Self {
        Self::with(Cli::ClaudeCode, "true")
    }

    /// `gate` is the command of the only gate. `{home}` in it is the home directory.
    fn with(cli: Cli, gate: &str) -> Self {
        let home = TempHome::new();
        let agent = FakeCli::write_to(&home.path().join("agent"), cli);
        let options = agent.configure(home.path(), "true", Path::new(NOOK), true);
        let options: Vec<_> = options.iter().map(|arg| format!("'{arg}', ")).collect();
        let options = options.concat();
        let exec = match cli {
            Cli::ClaudeCode => "",
            Cli::Codex => "'exec', ",
            Cli::OpenCode => "'run', ",
        };
        let program = format!(
            "command = \"{}\"\nargs = [{exec}{options}'--', '{{prompt}}']\n",
            agent.path().display()
        );
        let gate = gate.replace("{home}", &home.path().display().to_string());
        let config = format!(
            "[[agent]]\nname = \"fake\"\nkind = \"{}\"\n{program}\
             [[agent]]\nname = \"plain\"\n{program}\
             [[gate]]\nname = \"test\"\ncommand = '''{gate}'''\n",
            cli.kind().name()
        );
        let origin = home.path().join("origin.git");
        let origin = origin.to_str().expect("the path is UTF-8");
        let [repo, colleague] = ["repo", "colleague"].map(|name| {
            let repo = TestRepo::init(home.path().join(name));
            repo.git(&["config", "user.name", "Dev"]);
            repo.git(&["config", "user.email", "dev@example.com"]);
            repo.git(&["remote", "add", "origin", origin]);
            repo
        });
        repo.write_nook_toml(&config);
        repo.commit("initial commit");
        repo.git(&["init", "--quiet", "--bare", origin]);
        repo.git(&["push", "--quiet", "--set-upstream", "origin", "main"]);
        colleague.git(&["pull", "--quiet", "origin", "main"]);
        { &home }.register_project("app", repo.path());
        Self {
            home,
            repo,
            colleague,
            agent,
        }
    }

    /// Pushes a new commit to `main` of the remote.
    fn publish(&self, name: &str) {
        self.colleague.write(name, "x\n");
        self.colleague.commit(name);
        self.colleague.git(&["push", "--quiet", "origin", "main"]);
    }

    /// What a person does who updates `main`.
    fn pull(&self) {
        self.publish("published");
        self.repo.git(&["pull", "--quiet"]);
    }

    fn path(&self, name: &str) -> String {
        self.home.path().join(name).display().to_string()
    }

    fn put(&self, name: &str) {
        fs::write(self.home.path().join(name), "").expect("the file should be written");
    }

    fn wait_for(&self, name: &str) {
        let path = self.home.path().join(name);
        wait_until(LONG, || path.exists().then_some(()).ok_or(name));
    }

    #[track_caller]
    fn nook(&self, args: &[&str]) -> String {
        let mut command = self.home.command(NOOK);
        let output = command.args(args).current_dir(self.repo.path()).output();
        let output = output.expect("nook should run");
        assert!(output.status.success(), "{args:?}: {output:?}");
        stdout_of(&output)
    }

    /// Waits until task 1 has ended, and returns what `nook status 1 --json` says about it.
    #[track_caller]
    fn ended(&self) -> Value {
        wait_until(LONG, || {
            let status = self.nook(&["status", "1", "--json"]);
            let mut status: Value = serde_json::from_str(&status).expect("the status is JSON");
            let task = status["task"].take();
            let state = task["state"].as_str().expect("a string").to_owned();
            let is_active = ["queued", "preparing", "running", "verifying"].contains(&&*state);
            if is_active { Err(state) } else { Ok(task) }
        })
    }

    /// Runs a task of `agent` that makes these calls. While it runs, a person does `act`.
    #[track_caller]
    fn run_as(&self, agent: &str, calls: &[(&str, Value)], act: impl FnOnce()) -> Value {
        let go = wait_until_exists(&format!("'{}'", self.path("go")));
        let mut all = calls.to_vec();
        all.push(bash(&format!(
            "echo done > work; touch '{}'; {go}",
            self.path("runs")
        )));
        self.agent.will_call(&all);
        self.nook(&["run", "--agent", agent, "do it"]);
        self.wait_for("runs");
        act();
        self.put("go");
        self.ended()
    }

    #[track_caller]
    fn run(&self, calls: &[(&str, Value)], act: impl FnOnce()) -> Value {
        self.run_as("fake", calls, act)
    }

    /// Runs a script of the agent that Nook only knows by its name.
    #[track_caller]
    fn run_script(&self, script: &str) -> Value {
        let path = self.path("script.sh");
        fs::write(&path, script).expect("the script should be written");
        self.run(&[bash(&format!("sh '{path}'"))], || {})
    }
}

fn bash(command: &str) -> (&'static str, Value) {
    ("Bash", json!({ "command": command }))
}

#[track_caller]
fn assert_passed(task: &Value) {
    assert_eq!(task["state"], "passed", "{task}");
    assert_eq!(task["signals"], json!([]));
}

/// Asserts that `task` needs a look because of one entry that names exactly `refs` and says
/// `probably` who changed them.
#[track_caller]
fn assert_one_entry(task: &Value, refs: &[&str], probably: &str) {
    assert_eq!(task["state"], "needs_review", "{task}");
    let signals = task["signals"].as_array().expect("signals is an array");
    let [signal] = &signals[..] else {
        panic!("{signals:?}");
    };
    assert_eq!(signal["kind"], "ref_changed");
    let subject = &signal["subject"];
    let named: Vec<&Value> = match subject["refs"].as_array() {
        Some(refs) => refs.iter().map(|changed| &changed["name"]).collect(),
        None => vec![&subject["name"]],
    };
    assert_eq!(named, refs);
    let detail = signal["detail"].as_str().expect("a string");
    assert!(detail.contains(probably), "{detail}");
}

#[test]
fn a_person_who_pulls_main_does_not_send_the_task_to_review() {
    for cli in [Cli::ClaudeCode, Cli::Codex, Cli::OpenCode] {
        let fixture = Fixture::with(cli, "true");
        let _stop = StopDaemon(&fixture.home);
        let before = fixture.repo.head();

        // What Nook refuses did not happen.
        let task = fixture.run(&[bash("git status"), bash("git push")], || fixture.pull());

        assert_ne!(fixture.repo.head(), before);
        assert_passed(&task);
    }
}

#[test]
fn a_pull_counts_as_one_also_if_the_remote_has_newer_commits_since() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    let task = fixture.run(&[], || {
        fixture.pull();
        fixture.publish("newer");
    });

    assert_passed(&task);
    let seen = fixture.repo.git(&["rev-parse", "refs/remotes/origin/main"]);
    assert_eq!(seen, fixture.repo.head(), "Nook moves no ref of the user");
}

/// Nothing shows that it was not the agent, so the task cannot pass.
#[test]
fn a_person_who_adds_and_removes_worktrees_gets_one_entry_that_says_so() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let (old, new) = (fixture.path("old"), fixture.path("new"));
    let repo = &fixture.repo;
    repo.git(&["worktree", "add", "--quiet", "-b", "old", &old]);

    let task = fixture.run(&[], || {
        repo.git(&["worktree", "add", "--quiet", "-b", "new", &new]);
        repo.git(&["worktree", "remove", &old]);
        repo.git(&["branch", "--quiet", "-D", "old"]);
    });

    assert_one_entry(&task, &["refs/heads/new", "refs/heads/old"], BY_A_PERSON);
    let status = fixture.nook(&["status", "1"]);
    let commit = fixture.repo.head();
    for line in [
        format!("refs/heads/new was created at {commit}"),
        format!("refs/heads/old was deleted at {commit}"),
    ] {
        assert!(
            status.lines().any(|shown| shown.trim() == line),
            "{line}: {status}"
        );
    }
}

#[test]
fn an_agent_that_creates_moves_and_deletes_branches_sends_the_task_to_review() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.repo.branch("moved").branch("gone");

    let task = fixture.run(
        &[
            bash("git commit --quiet --allow-empty -m more"),
            bash("git branch made"),
            bash("git branch --force moved HEAD"),
            bash("git branch -D gone"),
            // What it does later takes nothing back.
            bash("git status"),
        ],
        || {},
    );

    let refs = ["refs/heads/gone", "refs/heads/made", "refs/heads/moved"];
    assert_one_entry(&task, &refs, BY_THE_AGENT);
}

#[test]
fn an_agent_that_pulls_main_sends_the_task_to_review() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.publish("published");

    let pull = format!("git -C '{}' pull --quiet", fixture.repo.path().display());
    let task = fixture.run(&[bash(&pull)], || {});

    assert_one_entry(&task, &["refs/heads/main"], BY_THE_AGENT);
}

#[test]
fn a_pull_counts_if_nook_does_not_know_what_the_agent_ran() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    let task = fixture.run_as("plain", &[], || fixture.pull());

    assert_one_entry(&task, &["refs/heads/main"], UNKNOWN);
}

/// The script writes the remote-tracking branch too, so only the remote can tell.
#[test]
fn a_commit_that_a_script_calls_one_of_the_remote_sends_the_task_to_review() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    let task = fixture.run_script(&format!(
        "cd '{}' && git commit --quiet --allow-empty -m forged &&\n\
         git update-ref refs/remotes/origin/main HEAD\n",
        fixture.repo.path().display()
    ));

    assert_one_entry(&task, &["refs/heads/main"], BY_A_PERSON);
}

#[test]
fn main_that_a_script_moves_from_the_worktree_of_the_task_sends_it_to_review() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.publish("published");

    let task = fixture
        .run_script("git fetch --quiet origin main && git update-ref refs/heads/main FETCH_HEAD\n");

    let published = fixture.colleague.head();
    let main = fixture.repo.git(&["rev-parse", "refs/heads/main"]);
    assert_eq!(main, published);
    assert_one_entry(&task, &["refs/heads/main"], BY_A_PERSON);
}

#[test]
fn main_that_goes_back_to_an_older_commit_of_the_remote_sends_the_task_to_review() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.pull();

    let task = fixture.run(&[], || {
        fixture.repo.git(&["reset", "--quiet", "--hard", "HEAD~1"]);
    });

    assert_one_entry(&task, &["refs/heads/main"], BY_A_PERSON);
}

#[test]
fn a_pull_counts_if_the_remote_cannot_be_asked() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    let task = fixture.run(&[], || {
        fixture.pull();
        fs::rename(fixture.path("origin.git"), fixture.path("away")).expect("it should be moved");
    });

    assert_one_entry(&task, &["refs/heads/main"], BY_A_PERSON);
}

/// Git also lists the other branch if it is asked for `refs/heads/main`.
#[test]
fn a_pull_counts_if_only_a_branch_with_a_similar_name_has_the_commit() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    let task = fixture.run(&[], || {
        fixture.pull();
        let origin = fixture.home.path().join("origin.git");
        let similar = "refs/heads/a/refs/heads/main";
        git(&origin, &["update-ref", similar, "refs/heads/main"]);
        git(&origin, &["update-ref", "-d", "refs/heads/main"]);
    });

    assert_one_entry(&task, &["refs/heads/main"], BY_A_PERSON);
}

/// The setting could have made another repository the remote.
#[test]
fn a_pull_counts_if_a_git_setting_changed_too() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    let task = fixture.run(&[], || {
        fixture.pull();
        fixture.repo.git(&["config", "remote.origin.prune", "true"]);
    });

    assert_eq!(task["state"], "error", "{task}");
    let reason = task["reason"].as_str().expect("a string");
    for part in ["config remote.origin.prune", "refs/heads/main moved from"] {
        assert!(reason.contains(part), "{reason}");
    }
}

#[test]
fn a_branch_next_to_a_pull_is_the_only_one_that_counts() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);

    let task = fixture.run(&[], || {
        fixture.pull();
        fixture.repo.branch("new");
    });

    assert_one_entry(&task, &["refs/heads/new"], BY_A_PERSON);
}

/// No agent runs then.
#[test]
fn a_pull_during_a_recheck_does_not_count() {
    let go = wait_until_exists("'{home}/go'");
    let gate = format!("touch '{{home}}/checks'; {go}; test -e '{{home}}/good'");
    let fixture = Fixture::with(Cli::ClaudeCode, &gate);
    let _stop = StopDaemon(&fixture.home);
    assert_eq!(fixture.run(&[], || {})["state"], "failed");
    for name in ["go", "checks"] {
        fs::remove_file(fixture.path(name)).expect("the file should be removed");
    }
    fixture.put("good");

    fixture.nook(&["task", "recheck", "1"]);
    fixture.wait_for("checks");
    fixture.pull();
    fixture.put("go");

    let task = fixture.ended();
    let signals = task["signals"].as_array().expect("signals is an array");
    let kinds: Vec<&Value> = signals.iter().map(|signal| &signal["kind"]).collect();
    assert_eq!(kinds, ["result_changed"], "{task}");
}
