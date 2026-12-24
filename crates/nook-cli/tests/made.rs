//! Tests of what `worktree.setup` makes and Git does not ignore, through the binary and the
//! daemon.

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use common::{LONG, StopDaemon};
use nook_core::paths::NookDir;
use nook_core::store::EventStore;
use nook_core::task::TaskId;
use nook_test_support::{TempHome, TestRepo, stderr_of, stdout_of, wait_until, write_executable};
use serde_json::{Value, json};

const PASSING: &str = "[[gate]]\nname = \"test\"\ncommand = \"true\"\n";

/// Makes what an installation of a Python package leaves, and a file beside tracked ones.
const EGG: &str = "mkdir -p shelf.egg-info; echo meta > shelf.egg-info/PKG-INFO; \
                   echo one > shelf.egg-info/edited; echo made > src/made";

/// Makes a directory with more files than Nook records.
const MANY: &str = "mkdir node_modules; cd node_modules; touch $(seq 501)";

/// The registered project `app`, whose `src/base` is committed.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    /// `agent` is a script, in which `$n` is the number of the run over all tasks.
    fn new(setup: &str, agent: &str, gates: &str) -> Self {
        let home = TempHome::new();
        let runs = home.path().join("runs");
        let script = format!(
            "#!/bin/sh\necho run >> '{0}'\nn=$(grep -c run '{0}')\n{agent}\n",
            runs.display()
        );
        write_executable(&home.path().join("agent"), &script);
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        repo.write("src/base", "x\n");
        let fixture = Self { home, repo };
        fixture.write_config(setup, gates);
        fixture.repo.commit("initial commit");
        fixture.home.register_project("app", fixture.repo.path());
        fixture
    }

    fn write_config(&self, setup: &str, gates: &str) {
        self.repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
             [worktree]\nsetup = '''{setup}'''\n{gates}",
            self.home.path().join("agent").display()
        ));
    }

    /// Runs `nook` with `args`, which must exit with `code`.
    #[track_caller]
    fn nook(&self, args: &[&str], code: i32) -> Output {
        let mut command = self.home.command(env!("CARGO_BIN_EXE_nook"));
        let command = command.args(args).current_dir(self.repo.path());
        let output = command.output().expect("nook should run");
        assert_eq!(output.status.code(), Some(code), "{args:?}: {output:?}");
        output
    }

    /// Runs task 1 to its end.
    #[track_caller]
    fn run(&self, code: i32) {
        self.nook(&["run", "a prompt", "--wait"], code);
    }

    /// Retries task 1 and waits until it has ended again.
    #[track_caller]
    fn retry(&self) {
        self.nook(&["task", "retry", "1"], 0);
        let project = "app".parse().expect("the name is valid");
        let store = EventStore::open(&NookDir::new(self.home.nook_dir()), &project)
            .expect("the store should open");
        wait_until(LONG, || {
            let id = TaskId::new(1).expect("the ID is valid");
            let state = store.task(id).expect("the task should be read").state;
            state.is_finished().then_some(()).ok_or(state)
        });
    }

    #[track_caller]
    fn details(&self) -> Value {
        let output = self.nook(&["status", "1", "--json"], 0);
        let mut json: Value = serde_json::from_slice(&output.stdout).expect("the output is JSON");
        json["task"].take()
    }

    fn worktree(&self) -> PathBuf {
        self.home.nook_dir().join("worktrees/app/nook-1")
    }

    /// The files on the branch of task 1 that the base branch does not have.
    fn added(&self) -> Vec<String> {
        let args = ["diff", "--name-only", "--diff-filter=A", "main", "nook/1"];
        let names = self.repo.git(&args);
        names.lines().map(str::to_owned).collect()
    }

    /// Cleans task 1, which must remove its worktree.
    #[track_caller]
    fn clean(&self) {
        self.nook(&["task", "clean", "1"], 0);
        assert!(!self.worktree().exists());
    }
}

#[test]
fn what_the_setup_made_is_not_committed_and_the_work_of_the_agent_beside_it_is() {
    let fixture = Fixture::new(
        EGG,
        "echo new > shelf.egg-info/new; echo two > shelf.egg-info/edited; echo x > src/code",
        // The second one starts only if the worktree is as the commit says.
        "[[gate]]\nname = \"same\"\ncommand = \"echo meta > shelf.egg-info/PKG-INFO\"\n\
         [[gate]]\nname = \"test\"\ncommand = \"grep -q made src/made\"\n",
    );
    let _stop = StopDaemon(&fixture.home);

    fixture.run(0);

    let added = ["shelf.egg-info/edited", "shelf.egg-info/new", "src/code"];
    assert_eq!(fixture.added(), added);
    let details = fixture.details();
    assert_eq!(details["state"], "passed");
    assert_eq!(details["signals"], json!([]));
    let made = json!([
        {"ignore": "/shelf.egg-info/", "as_a_whole": false},
        {"ignore": "/src/made", "as_a_whole": false},
    ]);
    assert_eq!(details["made_by_setup"], made);
    let text = stdout_of(&fixture.nook(&["status", "1"], 0));
    let section = "\nmade by the setup and left out of the change\n  \
                   /shelf.egg-info/  left out, except for files that change later\n  \
                   /src/made         left out, except for files that change later\n  \
                   Git does not ignore this. To make it, add these lines to the .gitignore in \
                   the root of the repository.\n";
    assert!(text.contains(section), "{text}");
    fixture.clean();
}

#[test]
fn nothing_is_said_about_a_setup_that_leaves_only_ignored_files() {
    let fixture = Fixture::new("echo x > made", "echo x > code", PASSING);
    let _stop = StopDaemon(&fixture.home);
    fixture.repo.write(".gitignore", "/made\n");
    fixture.repo.commit("ignore it");

    fixture.run(0);

    assert_eq!(fixture.details()["made_by_setup"], json!([]));
    let text = stdout_of(&fixture.nook(&["status", "1"], 0));
    assert!(!text.contains("made by the setup"), "{text}");
}

#[test]
fn a_large_directory_is_left_out_as_a_whole_except_for_what_the_agent_committed() {
    let fixture = Fixture::new(
        MANY,
        "git add node_modules/1; git commit -qm 'by the agent'; echo tracked > node_modules/1\n\
         echo changed > node_modules/2; echo new > node_modules/new; echo x > code",
        PASSING,
    );
    let _stop = StopDaemon(&fixture.home);

    fixture.run(0);

    assert_eq!(fixture.added(), ["code", "node_modules/1"]);
    let tracked = fixture.repo.git(&["show", "nook/1:node_modules/1"]);
    assert_eq!(tracked, "tracked");
    let made = json!([{"ignore": "/node_modules/", "as_a_whole": true}]);
    assert_eq!(fixture.details()["made_by_setup"], made);
    let text = stdout_of(&fixture.nook(&["status", "1"], 0));
    let line = "  /node_modules/  left out, with everything that changes in it\n";
    assert!(text.contains(line), "{text}");
    fixture.clean();
}

#[test]
fn an_agent_can_add_what_the_setup_made_to_the_gitignore() {
    let fixture = Fixture::new(EGG, "echo /shelf.egg-info/ > .gitignore", PASSING);
    let _stop = StopDaemon(&fixture.home);

    fixture.run(0);

    assert_eq!(fixture.added(), [".gitignore"]);
    fixture.clean();
}

#[test]
fn an_agent_that_only_leaves_what_the_setup_made_has_changed_nothing() {
    let fixture = Fixture::new(EGG, "true", PASSING);
    let _stop = StopDaemon(&fixture.home);

    fixture.run(6);

    assert_eq!(fixture.details()["signals"][0]["kind"], "nothing_changed");
}

#[test]
fn a_gate_that_changes_what_the_setup_made_stops_the_next_one() {
    let fixture = Fixture::new(
        EGG,
        "echo x > code",
        "[[gate]]\nname = \"change\"\ncommand = \"echo two > src/made\"\n\
         [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
    );
    let _stop = StopDaemon(&fixture.home);

    fixture.run(5);

    let reason = fixture.details()["reason"].to_string();
    assert!(reason.contains("src/made"), "{reason}");
    // It is the work of somebody now.
    let refused = stderr_of(&fixture.nook(&["task", "clean", "1"], 1));
    assert!(refused.contains("?? src/made"), "{refused}");
    assert!(!refused.contains("egg-info"), "{refused}");
}

#[test]
fn the_record_holds_for_a_retry_in_the_same_worktree_and_is_made_anew_after_a_drop() {
    let fixture = Fixture::new(
        EGG,
        "echo x > code-$n; if [ $n = 1 ]; then echo two > src/made; exit 7; fi",
        PASSING,
    );
    let _stop = StopDaemon(&fixture.home);
    fixture.run(5);

    fixture.retry();

    assert_eq!(fixture.details()["state"], "passed");
    assert_eq!(fixture.added(), ["code-1", "code-2", "src/made"]);

    fixture.nook(&["task", "drop", "1", "--note", "not now"], 0);
    assert!(!fixture.worktree().exists());
    assert_eq!(fixture.details()["made_by_setup"], json!([]));
    assert_eq!(fixture.added(), ["code-1", "code-2", "src/made"]);

    fixture.retry();

    let details = fixture.details();
    assert_eq!(details["state"], "passed", "{details:#}");
    assert_eq!(
        fixture.added(),
        ["code-1", "code-2", "code-3", "src/made"],
        "{details:#}"
    );
    // The branch has the other file now, so the setup changes what is tracked.
    let made = json!([{"ignore": "/shelf.egg-info/", "as_a_whole": false}]);
    assert_eq!(details["made_by_setup"], made);
    fixture.clean();
}

#[test]
fn what_was_not_committed_is_kept_by_a_drop_without_what_the_setup_made() {
    let fixture = Fixture::new(EGG, "echo x > code; exit 7", PASSING);
    let _stop = StopDaemon(&fixture.home);
    fixture.run(5);

    fixture.nook(&["task", "drop", "1", "--note", "not now"], 0);

    assert!(!fixture.worktree().exists());
    assert_eq!(fixture.added(), ["code"]);
}

#[test]
fn after_a_setup_that_failed_the_work_of_a_person_is_told_from_what_it_made() {
    let fixture = Fixture::new("echo x > half; exit 3", "echo x > code", PASSING);
    let _stop = StopDaemon(&fixture.home);
    fixture.run(5);
    fs::write(fixture.worktree().join("note"), "by a person\n").expect("written");
    fixture.write_config("echo x > whole", PASSING);
    fixture
        .repo
        .git(&["commit", "-q", "-a", "-m", "fix the setup"]);

    fixture.retry();

    assert_eq!(fixture.details()["state"], "passed");
    assert_eq!(fixture.added(), ["code", "note"]);
    fixture.clean();
}

#[test]
fn the_worktree_of_a_setup_that_failed_can_be_removed() {
    let fixture = Fixture::new("echo x > half; exit 3", "true", PASSING);
    let _stop = StopDaemon(&fixture.home);

    fixture.run(5);

    assert!(fixture.worktree().join("half").exists());
    fixture.clean();
}
