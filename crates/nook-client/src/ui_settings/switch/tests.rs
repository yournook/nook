use nook_protocol::paths::NookDir;
use nook_test_support::TempHome;

use super::{Switch, Switches};

/// On Linux, `systemctl` refuses it, because nothing of a unit is in the home of a test.
#[cfg(target_os = "macos")]
#[test]
fn the_start_at_login_is_turned_on_and_off() {
    use crate::at_login::AtLogin;

    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let with = |program: &str| Switches {
        nook: nook.clone(),
        at_login: Ok(AtLogin::of(program.as_ref(), home.path(), &nook)),
    };
    let here = with("/opt/nook");
    let off = here.look(Switch::AtLogin).unwrap();
    assert!(!off.is_on && off.about.starts_with("Waiting and planned"));
    assert!(here.turn(Switch::AtLogin, true).unwrap().is_on);
    assert!(here.look(Switch::AtLogin).unwrap().is_on);
    let other = with("/opt/new/nook").look(Switch::AtLogin).unwrap();
    assert!(!other.is_on && other.about.starts_with("Another nook"));
    assert!(!here.turn(Switch::AtLogin, false).unwrap().is_on);
    assert!(!nook.config_file().exists());
}

#[test]
fn each_switch_changes_only_what_it_is_about() {
    let home = TempHome::new();
    let why = || "nook is not installed".to_owned();
    let switches = Switches {
        nook: NookDir::new(home.nook_dir()),
        at_login: Err(why()),
    };
    assert_eq!(switches.look(Switch::AtLogin), Err(why()));
    assert_eq!(switches.turn(Switch::AtLogin, true), Err(why()));
    assert!(!switches.look(Switch::AutoMerge).unwrap().is_on);
    let turned = switches.turn(Switch::AutoMerge, true).unwrap();
    assert!(turned.is_on && turned.about.contains("auto_merge = true"));
    assert!(switches.look(Switch::AutoMerge).unwrap().is_on);
}
