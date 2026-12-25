//! What deleting a directory needs from macOS. Linux does not compile this, so
//! `scripts/mutants.sh` leaves it out there.

use std::os::fd::AsFd;

use rustix::fs::{AtFlags, Mode, chmodat};
use rustix::io::Errno;
use rustix::path::Arg;

/// Lets the user list and change the directory `name` in `parent`. It never does that to what a
/// link leads to.
pub(crate) fn make_writable(parent: impl AsFd, name: impl Arg) -> Result<(), Errno> {
    chmodat(parent, name, Mode::RWXU, AtFlags::SYMLINK_NOFOLLOW)
}
