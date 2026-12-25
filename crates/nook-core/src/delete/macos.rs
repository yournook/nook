//! What deleting a directory needs from macOS. Linux does not compile this, so
//! `scripts/mutants.sh` leaves it out there.

use std::os::fd::AsFd;

use rustix::fs::{AtFlags, FileType, Mode, chmodat, statat};
use rustix::io::Errno;
use rustix::path::Arg;

/// Lets the user list and change the directory `name` in `parent`. It never does that to what a
/// link leads to, and fails for anything else than a directory.
pub(crate) fn make_writable(parent: impl AsFd, name: impl Arg) -> Result<(), Errno> {
    let name = name.into_c_str()?;
    let found = statat(&parent, &*name, AtFlags::SYMLINK_NOFOLLOW)?;
    if !FileType::from_raw_mode(found.st_mode).is_dir() {
        return Err(Errno::NOTDIR);
    }
    chmodat(&parent, &*name, Mode::RWXU, AtFlags::SYMLINK_NOFOLLOW)
}
