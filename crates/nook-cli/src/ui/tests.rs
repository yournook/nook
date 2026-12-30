use std::collections::BTreeMap;
use std::fs;

use nook_test_support::TempHome;
use nook_tui::ui_settings::Setting;

use super::*;

#[test]
fn the_old_place_is_the_file_of_the_home_directory() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path());
    assert_eq!(old_place(&nook), Ok(BTreeMap::new()));
    fs::write(nook.config_file(), "[screen]\nmotion = false\n").unwrap();
    assert_eq!(
        old_place(&nook),
        Ok(BTreeMap::from([(Setting::Motion, false)]))
    );
    fs::write(
        nook.config_file(),
        "max_parallel = 0\n[screen]\nmotion = false\n",
    )
    .unwrap();
    let why = old_place(&nook).unwrap_err();
    assert!(why.contains("max_parallel: must be at least 1"), "{why}");
}
