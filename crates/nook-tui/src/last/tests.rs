use nook_client::ssh::Host;
use nook_protocol::paths::NookDir;
use nook_test_support::TempHome;

use super::{Last, file, load, replace, save};

fn last(project: &str, group: Option<&str>, folded: &[&str]) -> Last {
    Last {
        project: project.parse().unwrap(),
        group: group.map(|id| id.parse().unwrap()),
        folded: folded.iter().map(|id| id.parse().unwrap()).collect(),
    }
}

#[test]
fn what_was_saved_last_is_loaded_and_a_damaged_file_is_like_none() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    std::fs::create_dir_all(nook.root()).unwrap();
    let path = file(&nook, &(&nook).into());
    assert_eq!(load(&path), None);

    for saved in [
        last("website-k3x9", None, &[]),
        last("app", Some("shop-1"), &["shop-1", "tools-2"]),
        last("app", None, &["tools-2"]),
    ] {
        save(&path, &saved);
        assert_eq!(load(&path), Some(saved));
    }

    for damaged in [&b""[..], b"Not a name", b"\xff"] {
        std::fs::write(&path, damaged).unwrap();
        assert_eq!(load(&path), None);
    }
}

#[test]
fn what_another_terminal_ui_saved_meanwhile_is_not_replaced() {
    let home = TempHome::new();
    let path = home.path().join("last");
    let (first, then) = (
        last("app", Some("shop"), &[]),
        last("api", Some("shop"), &[]),
    );
    save(&path, &first);
    replace(&path, &first, &then);
    assert_eq!(load(&path), Some(then.clone()));

    let of_another = last("docs", None, &[]);
    save(&path, &of_another);
    replace(&path, &then, &first);
    assert_eq!(load(&path), Some(of_another));
}

#[test]
fn a_file_from_before_there_were_groups_is_read_and_an_unknown_line_is_left_out() {
    let home = TempHome::new();
    let path = home.path().join("last");

    std::fs::write(&path, "app\n").unwrap();
    assert_eq!(load(&path), Some(last("app", None, &[])));

    std::fs::write(&path, "app\ngroup Not an id\nlater x\nfolded shop-1\n").unwrap();
    assert_eq!(load(&path), Some(last("app", None, &["shop-1"])));
}

#[test]
fn each_machine_has_a_project_that_was_open_last() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    std::fs::create_dir_all(nook.root()).unwrap();
    let on = |host| file(&nook, &Host::new(host, &nook).unwrap().into());
    let files = [
        file(&nook, &(&nook).into()),
        on("build"),
        on("ssh://me@build:22"),
    ];
    for (file, name) in files.iter().zip(["one", "two", "three"]) {
        save(file, &last(name, None, &[]));
    }
    for (file, name) in files.iter().zip(["one", "two", "three"]) {
        assert_eq!(load(file), Some(last(name, None, &[])));
    }
}
