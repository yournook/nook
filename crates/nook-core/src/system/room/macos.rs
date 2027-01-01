//! Linux does not compile this file, so `scripts/mutants.py` leaves it out there.

use std::path::Path;
use std::process::Command;

use rustix::fs::StatFs;
pub(super) use rustix::fs::statfs as stat;

use crate::Error;
use crate::system::spawn;

/// Bytes that a normal user can still write. The counts of `statvfs` have only 32 bits, so a disk
/// with a little more than 17.6 TB free would look full with it.
pub(super) fn free_of(stat: &StatFs) -> u64 {
    stat.f_bavail.saturating_mul(stat.f_bsize.into())
}

/// Must be called where it may block. The program is the one below `root`. Only the level "critical"
/// counts, because "warning" was seen for minutes while normal builds went on without an error, see
/// section 20 of `docs/platform-behavior.md`.
pub(super) fn is_short(root: &Path) -> Result<bool, Error> {
    let name = "kern.memorystatus_vm_pressure_level";
    let output = spawn::output(Command::new(root.join("usr/sbin/sysctl")).args(["-n", name]))
        .map_err(|error| Error::failed("could not run /usr/sbin/sysctl", error))?;
    is_critical(&String::from_utf8_lossy(&output.stdout))
}

/// 1 is normal, 2 is a warning.
fn is_critical(level: &str) -> Result<bool, Error> {
    let number: Option<u32> = level.trim().parse().ok();
    number
        .map(|level| level >= 4)
        .ok_or_else(|| Error::other(format!("sysctl said {level:?} about the memory")))
}

#[cfg(test)]
mod tests;
