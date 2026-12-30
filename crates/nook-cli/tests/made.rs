//! Tests of what `worktree.setup` makes and Git does not ignore, through the binary and the
//! daemon. They protect `docs/task-model.md#what-the-setup-made`.

mod common;

use std::fs;

use common::project::{FAKE, Project};
use nook_test_support::{TempHome, write_executable};
use serde_json::json;

const PASSING: &str = "[[gate]]\nname = \"test\"\ncommand = \"true\"\n";

/// Makes what an installation of a Python package leaves, and a file beside tracked ones.
const EGG: &str = "mkdir -p shelf.egg-info; echo meta > shelf.egg-info/PKG-INFO; \
                   echo one > shelf.egg-info/edited; echo made > src/made";

/// Makes a directory with more files than Nook records.
const MANY: &str = "mkdir node_modules; cd node_modules; touch $(seq 501)";

/// What is in `nook.toml`.
fn with_setup(setup: &str, gates: &str) -> String {
    format!("{FAKE}[worktree]\nsetup = '''{setup}'''\n{gates}")
}

impl Project {
    /// `agent` is a script, in which `$n` is the number of the run over all tasks.
    fn new(setup: &str, agent: &str, gates: &str) -> Self {
        let home = TempHome::new();
        let script = format!(
            "#!/bin/sh\necho run >> '{0}'\nn=$(grep -c run '{0}')\n{agent}\n",
            home.path().join("runs").display()
        );
        write_executable(&home.path().join("agent.sh"), &script);
        Self::create(home, &[("src/base", "x\n")], &with_setup(setup, gates))
    }

    fn write_config(&self, setup: &str, gates: &str) {
        let home = self.home.path().display().to_string();
        let settings = with_setup(setup, gates).replace("{home}", &home);
        self.repo.write_nook_toml(&settings);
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
        self.wait_until_ended(1);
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
        assert!(!self.worktree(1).exists());
    }
}

#[test]
fn what_the_setup_made_is_not_committed_and_the_work_of_the_agent_beside_it_is() {
    let fixture = Project::new(
        EGG,
        "echo new > shelf.egg-info/new; echo two > shelf.egg-info/edited; echo x > src/code",
        // The second one starts only if the worktree is as the commit says.
        "[[gate]]\nname = \"same\"\ncommand = \"echo meta > shelf.egg-info/PKG-INFO\"\n\
         [[gate]]\nname = \"test\"\ncommand = \"grep -q made src/made\"\n",
    );

    fixture.run(0);

    let added = ["shelf.egg-info/edited", "shelf.egg-info/new", "src/code"];
    assert_eq!(fixture.added(), added);
    let details = fixture.details(1);
    assert_eq!(details["state"], "passed");
    assert_eq!(details["signals"], json!([]));
    let made = json!([
        {"ignore": "/shelf.egg-info/", "as_a_whole": false},
        {"ignore": "/src/made", "as_a_whole": false},
    ]);
    assert_eq!(details["made_by_setup"], made);
    let text = fixture.prints(&["status", "1"]);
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
    let fixture = Project::new("echo x > made", "echo x > code", PASSING);
    fixture.repo.write(".gitignore", "/made\n");
    fixture.repo.commit("ignore it");

    fixture.run(0);

    assert_eq!(fixture.details(1)["made_by_setup"], json!([]));
    let text = fixture.prints(&["status", "1"]);
    assert!(!text.contains("made by the setup"), "{text}");
}

#[test]
fn a_large_directory_is_left_out_as_a_whole_except_for_what_the_agent_committed() {
    let fixture = Project::new(
        MANY,
        "git add node_modules/1; git commit -qm 'by the agent'; echo tracked > node_modules/1\n\
         echo changed > node_modules/2; echo new > node_modules/new; echo x > code",
        PASSING,
    );

    fixture.run(0);

    assert_eq!(fixture.added(), ["code", "node_modules/1"]);
    let tracked = fixture.repo.git(&["show", "nook/1:node_modules/1"]);
    assert_eq!(tracked, "tracked");
    let made = json!([{"ignore": "/node_modules/", "as_a_whole": true}]);
    assert_eq!(fixture.details(1)["made_by_setup"], made);
    let text = fixture.prints(&["status", "1"]);
    let line = "  /node_modules/  left out, with everything that changes in it\n";
    assert!(text.contains(line), "{text}");
    fixture.clean();
}

#[test]
fn an_agent_can_add_what_the_setup_made_to_the_gitignore() {
    let fixture = Project::new(EGG, "echo /shelf.egg-info/ > .gitignore", PASSING);

    fixture.run(0);

    assert_eq!(fixture.added(), [".gitignore"]);
    fixture.clean();
}

#[test]
fn an_agent_that_only_leaves_what_the_setup_made_has_changed_nothing() {
    let fixture = Project::new(EGG, "true", PASSING);

    fixture.run(6);

    assert_eq!(fixture.details(1)["signals"][0]["kind"], "nothing_changed");
}

#[test]
fn a_gate_that_changes_what_the_setup_made_stops_the_next_one() {
    let fixture = Project::new(
        EGG,
        "echo x > code",
        "[[gate]]\nname = \"change\"\ncommand = \"echo two > src/made\"\n\
         [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
    );

    fixture.run(5);

    let reason = fixture.details(1)["reason"].to_string();
    assert!(reason.contains("src/made"), "{reason}");
    // It is the work of somebody now.
    let refused = fixture.refused(&["task", "clean", "1"]);
    assert!(refused.contains("?? src/made"), "{refused}");
    assert!(!refused.contains("egg-info"), "{refused}");
}

#[test]
fn the_record_holds_for_a_retry_in_the_same_worktree_and_is_made_anew_after_a_drop() {
    let fixture = Project::new(
        EGG,
        "echo x > code-$n; if [ $n = 1 ]; then echo two > src/made; exit 7; fi",
        PASSING,
    );
    fixture.run(5);

    fixture.retry();

    assert_eq!(fixture.details(1)["state"], "passed");
    assert_eq!(fixture.added(), ["code-1", "code-2", "src/made"]);

    fixture.nook(&["task", "drop", "1", "--note", "not now"], 0);
    assert!(!fixture.worktree(1).exists());
    assert_eq!(fixture.details(1)["made_by_setup"], json!([]));
    assert_eq!(fixture.added(), ["code-1", "code-2", "src/made"]);

    fixture.retry();

    let details = fixture.details(1);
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
    let fixture = Project::new(EGG, "echo x > code; exit 7", PASSING);
    fixture.run(5);

    fixture.nook(&["task", "drop", "1", "--note", "not now"], 0);

    assert!(!fixture.worktree(1).exists());
    assert_eq!(fixture.added(), ["code"]);
}

#[test]
fn after_a_setup_that_failed_the_work_of_a_person_is_told_from_what_it_made() {
    let fixture = Project::new("echo x > half; exit 3", "echo x > code", PASSING);
    fixture.run(5);
    fs::write(fixture.worktree(1).join("note"), "by a person\n").expect("written");
    fixture.write_config("echo x > whole", PASSING);
    fixture
        .repo
        .git(&["commit", "-q", "-a", "-m", "fix the setup"]);

    fixture.retry();

    assert_eq!(fixture.details(1)["state"], "passed");
    assert_eq!(fixture.added(), ["code", "note"]);
    fixture.clean();
}

#[test]
fn the_worktree_of_a_setup_that_failed_can_be_removed() {
    let fixture = Project::new("echo x > half; exit 3", "true", PASSING);

    fixture.run(5);

    assert!(fixture.worktree(1).join("half").exists());
    fixture.clean();
}
