use std::fs;

use nook_test_support::TempHome;

use super::{Member, about, clear, tell};

fn member(label: &str, clone: Result<&str, &str>) -> Member {
    Member {
        label: label.to_owned(),
        clone: clone.map(str::to_owned).map_err(str::to_owned),
    }
}

#[test]
fn a_lead_is_told_where_it_works_and_where_it_does_not() {
    let members = [
        member("App", Ok("/home/me/app")),
        member("API", Err("the project is stopped: too expensive")),
    ];

    let about = about(&"My shop".parse().unwrap(), &members);

    for says in [
        "the lead of the group \"My shop\"",
        "- App: `/home/me/app`\n",
        "- API: you do not work there now, because the project is stopped: too expensive\n",
        "Say in which project you are about to change something before you do it",
        "- `nook run \"<prompt>\"` makes a task",
        "To approve, reject, merge, close, or drop a task",
    ] {
        assert!(about.contains(says), "{says:?} is not in {about}");
    }
}

#[test]
fn only_what_nook_wrote_is_cleared() {
    let home = TempHome::new();
    let dir = home.path().join("groups/shop");
    tell(&dir, "first").unwrap();
    tell(&dir, "second").unwrap();
    for name in ["CLAUDE.md", "AGENTS.md"] {
        assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), "second");
    }
    fs::write(dir.join("notes.md"), "mine").unwrap();

    clear(&dir).unwrap();

    let left = fs::read_dir(&dir).unwrap();
    let left: Vec<_> = left.map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(left, ["notes.md"]);
    fs::remove_file(dir.join("notes.md")).unwrap();
    clear(&dir).unwrap();
    assert!(!dir.exists());
    clear(&dir).unwrap();
}
