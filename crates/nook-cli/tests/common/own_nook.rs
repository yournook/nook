//! A `nook` that a test may replace or delete.

use std::fs::{self, File, TryLockError};
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

use super::succeed;

/// How many tests can have one at the same time on macOS. Each needs a copy of the build, and macOS
/// checks all new copies one after the other, for a second or more each. With more of them, the first
/// tests would wait longer for that than the later ones wait for each other.
const COPIES: usize = 3;

/// The nook of this build, for hard links, and what lets no other test have the same file meanwhile.
/// Keep it until the last link is gone, so create it before the home that the links are in.
///
/// On macOS it is one of a few copies that all tests share, because of the check of a new one. No
/// hard link may be to the build itself: it changes with each link, and then the daemons of all other
/// tests start their steps from copies of their own. And whenever a name of a file goes, macOS can
/// kill a program that starts from another name of it, see `docs/platform-behavior.md`, section 22.
/// So only one test at a time has each copy.
#[derive(Debug)]
pub struct OwnNook {
    program: PathBuf,
    _alone: Option<File>,
}

impl OwnNook {
    #[track_caller]
    pub fn new() -> Self {
        let build = PathBuf::from(env!("CARGO_BIN_EXE_nook"));
        if !cfg!(target_os = "macos") {
            return Self {
                program: build,
                _alone: None,
            };
        }
        let shared = Path::new(env!("CARGO_TARGET_TMPDIR")).join("own-nook");
        let places: Vec<_> = (0..COPIES).map(|n| shared.join(n.to_string())).collect();
        for place in &places {
            fs::create_dir_all(place).expect("the directory should be created");
        }
        let (place, alone) = take_one(&places);
        Self {
            program: copy_in(place, &build),
            _alone: Some(alone),
        }
    }

    /// The file. It must not be changed or deleted, but a link to it can be.
    pub fn path(&self) -> &Path {
        &self.program
    }

    /// Puts it at `place`, instead of what is there.
    #[track_caller]
    pub fn place(&self, place: &Path) {
        match fs::remove_file(place) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                panic!("the program before should be removed: {error}")
            }
            _ => {}
        }
        match fs::hard_link(&self.program, place) {
            Err(error) if error.kind() == ErrorKind::CrossesDevices => {
                // Another process writes the file, because Linux runs none that a child of another
                // test may still hold open.
                let mut install = Command::new("install");
                let copied = install.args(["-m", "755"]).args([&self.program, place]);
                succeed(&copied.output().expect("install should run"));
            }
            linked => linked.expect("nook should be linked"),
        }
    }
}

/// The first of `places` that no other test has, and its lock. A test that is killed loses it.
#[track_caller]
fn take_one(places: &[PathBuf]) -> (&Path, File) {
    loop {
        for place in places {
            let lock = File::create(place.join("lock")).expect("the lock should be opened");
            match lock.try_lock() {
                Ok(()) => return (place, lock),
                Err(TryLockError::WouldBlock) => {}
                Err(TryLockError::Error(error)) => panic!("the lock should be tried: {error}"),
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// The copy of `build` in `place`, which macOS has checked. Whoever calls this has the lock.
#[track_caller]
fn copy_in(place: &Path, build: &Path) -> PathBuf {
    let file = fs::metadata(build).expect("nook is built");
    let (seconds, nanos) = (file.mtime(), file.mtime_nsec());
    let program = place.join(format!("{seconds}.{nanos}-{}-stripped", file.size()));
    if !program.exists() {
        for entry in fs::read_dir(place).expect("the directory should be read") {
            let entry = entry.expect("the directory should be read").path();
            // An older copy, or a directory that a test left when it was killed. What stays only
            // takes space.
            if entry.is_dir() {
                let _ = fs::remove_dir_all(entry);
            } else if !entry.ends_with("lock") {
                let _ = fs::remove_file(entry);
            }
        }
        // With a name that no other has, because the `strip` of a killed test can still run.
        let dir = tempfile::tempdir_in(place).expect("the directory should be created");
        let new = dir.path().join("nook");
        fs::copy(build, &new).expect("nook should be copied");
        // Each check reads the whole file, also after an update has replaced a link to it, and the
        // symbols are more than a third of it. The path, because another `strip` can come first.
        let stripped = Command::new("/usr/bin/strip").arg(&new).output();
        succeed(&stripped.expect("strip should run"));
        // The check, before a test measures time.
        let checked = Command::new(&new).arg("--version").output();
        succeed(&checked.expect("nook should run"));
        fs::rename(&new, &program).expect("the copy should get its name");
    }
    program
}
