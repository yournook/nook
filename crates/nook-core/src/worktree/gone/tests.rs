use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use nook_test_support::TempHome;

use super::is_gone;

#[test]
fn only_what_is_proved_to_be_gone_is_gone() {
    let home = TempHome::new();
    let path = |name: &str| home.path().join(name);
    fs::create_dir_all(path("disk/there")).unwrap();
    symlink(path("disk"), path("link")).unwrap();
    for there in ["disk/there", "link/there", "link"] {
        assert_eq!(is_gone(&path(there)), Ok(false), "{there}");
    }
    for gone in ["disk/gone", "gone/too", "link/gone"] {
        assert_eq!(is_gone(&path(gone)), Ok(true), "{gone}");
    }
    // Nobody knows where it would be.
    assert_eq!(is_gone(Path::new("no/such/path")), Ok(false));

    // The disk is away.
    fs::rename(path("disk"), path("away")).unwrap();
    let link = path("link");
    for unknown in ["link", "link/there", "link/there/below"] {
        let why = is_gone(&path(unknown)).unwrap_err();
        let says = format!("the link {} cannot be followed: ", link.display());
        assert!(why.starts_with(&says), "{unknown}: {why}");
    }
    // Something else is in its place.
    fs::write(path("disk"), "").unwrap();
    let unknown = path("disk/there");
    let why = is_gone(&unknown).unwrap_err();
    let says = format!("{} cannot be read: ", unknown.display());
    assert!(why.starts_with(&says), "{why}");
}
