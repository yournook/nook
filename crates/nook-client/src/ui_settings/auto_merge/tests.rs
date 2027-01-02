use std::fs;

use nook_protocol::paths::NookDir;
use nook_test_support::TempHome;

use super::{look, turn};

#[test]
fn the_switch_changes_only_its_own_line() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path());
    let file = nook.config_file();
    assert_eq!(look(&nook), Ok(false), "there is no file");
    assert_eq!(turn(&nook, true), Ok(true));
    let written = fs::read_to_string(&file).unwrap();
    assert_eq!(written, "[pull_request]\nauto_merge = true\n");

    let text = "# mine\nmax_parallel = 2\n\n[pull_request]  # all\nauto = true\n";
    fs::write(&file, text).unwrap();
    assert_eq!(look(&nook), Ok(false));
    assert_eq!(turn(&nook, true), Ok(true));
    let on = fs::read_to_string(&file).unwrap();
    assert_eq!(on, format!("{text}auto_merge = true\n"));
    assert_eq!(turn(&nook, false), Ok(false));
    let off = fs::read_to_string(&file).unwrap();
    assert_eq!(off, format!("{text}auto_merge = false\n"));
    assert!(!nook.ui_file().exists());
}

#[test]
fn a_file_with_a_mistake_is_left_alone() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path());
    let file = nook.config_file();
    let mistake = "~/.nook/nook.toml has a mistake. Correct it with an editor first";
    fs::write(&file, "[pull_request\n").unwrap();
    assert_eq!(look(&nook), Err(mistake.to_owned()));
    assert_eq!(turn(&nook, true), Err(mistake.to_owned()));
    assert_eq!(fs::read_to_string(&file).unwrap(), "[pull_request\n");

    fs::write(&file, "[pull_request]\nauto_merge = \"yes\"\n").unwrap();
    assert_eq!(look(&nook), Err(mistake.to_owned()));

    fs::write(&file, b"a = 1\n# caf\xe9\n").unwrap();
    let expected = "~/.nook/nook.toml, line 2: the text is not valid UTF-8";
    assert_eq!(look(&nook), Err(expected.to_owned()));
    assert_eq!(turn(&nook, true), Err(expected.to_owned()));

    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    let why = look(&nook).unwrap_err();
    assert!(
        why.starts_with("~/.nook/nook.toml cannot be read: "),
        "{why}"
    );
}
