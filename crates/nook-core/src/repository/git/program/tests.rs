use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use nook_test_support::TempHome;

#[cfg(target_os = "macos")]
use super::behind_apples;
use super::of_tools;

/// `/usr/bin/git` of a Mac follows the same order.
#[test]
fn the_tools_that_are_chosen_now_have_the_git() {
    let home = TempHome::new();
    let [xcode, command_line, other, link] =
        ["xcode", "command-line", "other", "link"].map(|name| home.path().join(name));
    let git_in = |tools: &Path| tools.join("usr/bin/git");
    let install = |tools: &Path| {
        fs::create_dir_all(tools.join("usr/bin")).unwrap();
        fs::write(git_in(tools), "").unwrap();
    };
    let of = |chosen: Option<&Path>| {
        let chosen = chosen.map(|tools| tools.as_os_str().to_owned());
        of_tools(chosen, &link, &[&xcode, &command_line])
    };

    assert_eq!(of(None), None, "no tools");
    install(&command_line);
    assert_eq!(of(None), Some(git_in(&command_line)));
    install(&xcode);
    assert_eq!(of(None), Some(git_in(&xcode)));

    fs::write(&link, "").unwrap();
    assert_eq!(of(None), None, "nobody can tell what is chosen");
    fs::remove_file(&link).unwrap();

    install(&other);
    symlink(&other, &link).unwrap();
    assert_eq!(of(None), Some(git_in(&other)), "somebody has switched");
    assert_eq!(of(Some(&xcode)), Some(git_in(&xcode)));

    // An update can take them away for a moment, and what is chosen is not replaced by others.
    fs::remove_dir_all(&other).unwrap();
    assert_eq!(of(None), None);
    fs::remove_file(&link).unwrap();
    fs::remove_file(git_in(&xcode)).unwrap();
    assert_eq!(of(None), None);
}

#[cfg(target_os = "macos")]
#[test]
fn only_the_git_of_apple_is_replaced_by_the_one_that_it_starts() {
    use std::process::Command;

    let mut find = Command::new("/usr/bin/xcrun");
    let found = crate::system::spawn::output(find.args(["--find", "git"])).unwrap();
    let found = String::from_utf8(found.stdout).unwrap();
    let behind = |path: &str| behind_apples(path.as_ref());

    assert_eq!(behind("/usr/bin:/bin"), Some(found.trim().into()));

    let home = TempHome::new();
    let bin = home.path().join("bin");
    let path = format!("{}:/usr/bin", bin.display());
    assert_eq!(behind(&path), Some(found.trim().into()));
    fs::create_dir(&bin).unwrap();
    fs::write(bin.join("git"), "").unwrap();
    assert_eq!(behind(&path), None, "somebody has installed another one");
}
