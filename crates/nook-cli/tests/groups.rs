//! Tests of `nook group`, `nook project join`, and `nook project leave`, through the binary
//! and the daemon.

mod common;

use common::project::{FAKE, Project, add_project};
use nook_test_support::{FakeAgent, TempHome, stderr_of};

impl Project {
    /// It has the projects `web` and `docs` too.
    fn new() -> Self {
        let settings = format!(
            "{FAKE}[[gate]]\nname = \"test\"\ncommand = \"true\"\n\
             [pull_request]\nauto = false\n"
        );
        let home = TempHome::new();
        let _ = FakeAgent::new().write("added", "x\n").write_to(home.path());
        for name in ["web", "docs"] {
            add_project(&home, name, name, &[], &settings);
        }
        Self::create(home, &[], &settings)
    }

    fn list(&self) -> String {
        self.prints(&["group", "list"])
    }
}

#[test]
fn a_group_is_made_renamed_and_removed_and_its_projects_keep_their_tasks() {
    let fixture = Project::new();
    fixture.prints(&["run", "a prompt", "--wait"]);
    let show = || {
        (
            fixture.prints(&["status", "1", "--json"]),
            fixture.prints(&["task", "log", "1"]),
        )
    };
    let before = show();
    assert_eq!(
        fixture.list(),
        "no group yet; to make one, run `nook group add <NAME>` in a project\n"
    );

    // The project of the current directory, or those that are named.
    let made = fixture.prints(&["group", "add", "shop"]);
    assert_eq!(made, "made the group \"shop\" of app\n");
    let made = fixture.prints(&["group", "add", "店 1", "web", "docs"]);
    assert_eq!(made, "made the group \"店 1\" of docs, web\n");
    assert_eq!(fixture.list(), "shop: app\n店 1: docs, web\n");

    let renamed = fixture.prints(&["group", "rename", "SHOP", "Store"]);
    assert_eq!(renamed, "renamed the group \"shop\" to \"Store\"\n");
    assert_eq!(fixture.list(), "Store: app\n店 1: docs, web\n");

    let removed = fixture.prints(&["group", "remove", "Store"]);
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
    let fixture = Project::new();
    fixture.prints(&["group", "add", "shop", "web"]);

    let joined = fixture.prints(&["project", "join", "shop"]);
    assert_eq!(joined, "the project \"app\" is in the group \"shop\"\n");
    fixture.prints(&["project", "join", "shop", "docs"]);
    assert_eq!(fixture.list(), "shop: app, docs, web\n");

    let left = fixture.prints(&["project", "leave", "docs"]);
    assert_eq!(left, "the project \"docs\" is in no group\n");
    fixture.prints(&["project", "leave"]);
    let gone = "removed the group \"shop\", which has no project left\n";
    let left = fixture.prints(&["project", "leave", "web"]);
    assert_eq!(left, format!("the project \"web\" is in no group\n{gone}"));

    // The same if a new group takes the last project, and if nook forgets it.
    fixture.prints(&["group", "add", "shop"]);
    let made = fixture.prints(&["group", "add", "other"]);
    assert_eq!(made, format!("made the group \"other\" of app\n{gone}"));
    let removed = fixture.prints(&["project", "remove", "app"]);
    assert!(
        removed.ends_with("removed the group \"other\", which has no project left\n"),
        "{removed}"
    );
}

#[test]
fn a_mistyped_group_is_not_made_and_the_error_says_which_there_are() {
    let fixture = Project::new();
    fixture.prints(&["group", "add", "shop", "web"]);

    for args in [
        &["project", "join", "shpo"][..],
        &["group", "remove", "shpo"],
        &["group", "rename", "shpo", "x"],
    ] {
        let said = fixture.refused(args);
        assert!(said.contains("there is no group \"shpo\""), "{said}");
        assert!(said.contains("the groups are \"shop\""), "{said}");
        assert!(said.contains("`nook group add \"shpo\"`"), "{said}");
    }
    // Two groups cannot look the same, and a name cannot draw on the terminal.
    let said = fixture.refused(&["group", "add", "ＳＨＯＰ"]);
    assert!(said.contains("there is a group \"shop\" already"), "{said}");
    let said = stderr_of(&fixture.nook(&["group", "add", "a\u{1b}[2J"], 2));
    assert!(said.contains("control character"), "{said}");
    assert!(!said.contains('\u{1b}'), "{said:?}");
    assert_eq!(fixture.list(), "shop: web\n");
}
