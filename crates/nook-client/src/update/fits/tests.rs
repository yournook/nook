use std::fs::{self, File};
use std::thread;

use nook_test_support::TempHome;

use super::*;

#[test]
fn a_daemon_that_is_starting_is_waited_for() {
    let home = TempHome::new();
    fs::create_dir(home.nook_dir()).unwrap();
    let nook = NookDir::new(home.nook_dir());
    ensure_fits_within(&nook, Duration::ZERO).unwrap();
    let lock = File::create(nook.daemon_lock()).unwrap();
    lock.lock().unwrap();

    let error = ensure_fits_within(&nook, Duration::ZERO).unwrap_err();

    assert_eq!(error.to_string(), "the daemon is still starting");
    let asks = thread::spawn(move || ensure_fits(&nook.into()));
    // It has gone again without an answer.
    lock.unlock().unwrap();
    asks.join().unwrap().unwrap();
}
