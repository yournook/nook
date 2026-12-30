//! Tests of `nook group`, `nook project join`, and `nook project leave`, through the binary
//! and the daemon.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::{StopDaemon, all_but_what_is_looked_up};
use nook_test_support::{FakeAgent, TempHome, TestRepo, stderr_of, stdout_of};

/// The registered projects `app`, `web`, and `docs`, in folders with these names. When they
/// were registered is not known, so nook lists them by their names.
struct Fixture {
    home: TempHome,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let agent = FakeAgent::new().write("added", "x\n").write_to(home.path());
        for name in ["app", "web", "docs"] {
            let repo = TestRepo::init(home.path().join(name));
            repo.set_user();
            repo.write_nook_toml(&format!(
                "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
                 [[gate]]\nname = \"test\"\ncommand = \"true\"\n\
                 [pull_request]\nauto = false\n",
                agent.path().display()
            ));
            repo.commit("initial commit");
            home.register_project(name, repo.path());
        }
        Self { home }
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    fn nook(&self, dir: &Path, args: &[&str]) -> Output {
        self.home
            .command(env!("CARGO_BIN_EXE_nook"))
            .args(args)
            .current_dir(dir)
            .output()
            .expect("nook should run")
    }

    /// What `args` prints in the folder of the project `app`.
    #[track_caller]
    fn succeed(&self, args: &[&str]) -> String {
        let output = self.nook(&self.dir("app"), args);
        assert!(output.status.success(), "{}", stderr_of(&output));
        stdout_of(&output)
    }

    #[track_caller]
    fn fail(&self, args: &[&str]) -> String {
        let output = self.nook(&self.dir("app"), args);
        assert!(!output.status.success(), "{output:?}");
        stderr_of(&output)
    }

    fn list(&self) -> String {
        self.succeed(&["group", "list"])
    }
}

#[test]
fn a_group_is_made_renamed_and_removed_and_its_projects_keep_their_tasks() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.succeed(&["run", "a prompt", "--wait"]);
    let show = || {
        (
            all_but_what_is_looked_up(&fixture.succeed(&["status", "1", "--json"])),
            fixture.succeed(&["task", "log", "1"]),
        )
    };
    let before = show();
    assert_eq!(
        fixture.list(),
        "no group yet; to make one, run `nook group add <NAME>` in a project\n"
    );

    // The project of the current directory, or those that are named.
    let made = fixture.succeed(&["group", "add", "shop"]);
    assert_eq!(made, "made the group \"shop\" of app\n");
    let made = fixture.succeed(&["group", "add", "店 1", "web", "docs"]);
    assert_eq!(made, "made the group \"店 1\" of docs, web\n");
    assert_eq!(fixture.list(), "shop: app\n店 1: docs, web\n");

    let renamed = fixture.succeed(&["group", "rename", "SHOP", "Store"]);
    assert_eq!(renamed, "renamed the group \"shop\" to \"Store\"\n");
    assert_eq!(fixture.list(), "Store: app\n店 1: docs, web\n");

    let removed = fixture.succeed(&["group", "remove", "Store"]);
    assert_eq!(
        removed,
        "removed the group \"Store\"\n\
         Its projects are kept with their tasks, and are in no group now: app\n"
    );
    assert_eq!(fixture.list(), "店 1: docs, web\n");
    assert_eq!(show(), before);
    assert!(
        fixture
            .home
            .nook_dir()
            .join("worktrees/app/nook-1/added")
            .exists()
    );
}

#[test]
fn a_project_moves_into_a_group_and_out_and_an_empty_group_goes_and_that_is_said() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.succeed(&["group", "add", "shop", "web"]);

    let joined = fixture.succeed(&["project", "join", "shop"]);
    assert_eq!(joined, "the project \"app\" is in the group \"shop\"\n");
    fixture.succeed(&["project", "join", "shop", "docs"]);
    assert_eq!(fixture.list(), "shop: app, docs, web\n");

    let left = fixture.succeed(&["project", "leave", "docs"]);
    assert_eq!(left, "the project \"docs\" is in no group\n");
    fixture.succeed(&["project", "leave"]);
    let gone = "removed the group \"shop\", which has no project left\n";
    let left = fixture.succeed(&["project", "leave", "web"]);
    assert_eq!(left, format!("the project \"web\" is in no group\n{gone}"));

    // The same if a new group takes the last project, and if nook forgets it.
    fixture.succeed(&["group", "add", "shop"]);
    let made = fixture.succeed(&["group", "add", "other"]);
    assert_eq!(made, format!("made the group \"other\" of app\n{gone}"));
    let removed = fixture.succeed(&["project", "remove", "app"]);
    assert!(
        removed.ends_with("removed the group \"other\", which has no project left\n"),
        "{removed}"
    );
}

#[test]
fn a_mistyped_group_is_not_made_and_the_error_says_which_there_are() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.succeed(&["group", "add", "shop", "web"]);

    for args in [
        &["project", "join", "shpo"][..],
        &["group", "remove", "shpo"],
        &["group", "rename", "shpo", "x"],
    ] {
        let said = fixture.fail(args);
        assert!(said.contains("there is no group \"shpo\""), "{said}");
        assert!(said.contains("the groups are \"shop\""), "{said}");
        assert!(said.contains("`nook group add \"shpo\"`"), "{said}");
    }
    // Two groups cannot look the same, and a name cannot draw on the terminal.
    let said = fixture.fail(&["group", "add", "ＳＨＯＰ"]);
    assert!(said.contains("there is a group \"shop\" already"), "{said}");
    let said = fixture.fail(&["group", "add", "a\u{1b}[2J"]);
    assert!(said.contains("control character"), "{said}");
    assert!(!said.contains('\u{1b}'), "{said:?}");
    assert_eq!(fixture.list(), "shop: web\n");
}
