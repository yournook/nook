//! Room on a machine with macOS.
//!
//! The mutation tests of CI run on Linux, which does not compile this file, so
//! `scripts/mutants.sh` leaves it out there. Its tests run on macOS.

use std::path::Path;
use std::process::Command;

use rustix::fs::StatFs;
pub(super) use rustix::fs::statfs as stat;

use crate::Error;
use crate::spawn;

/// How many bytes a normal user can still write. The counts of `statvfs` have only 32 bits, so a
/// disk with a little more than 2^32 free blocks, which are 17.6 TB, would look full with it.
pub(super) fn free_of(stat: &StatFs) -> u64 {
    stat.f_bavail.saturating_mul(stat.f_bsize.into())
}

/// Whether memory is short now. It must be called where it may block.
///
/// Only the level "critical" counts. The level "warning" was seen for minutes while normal builds
/// went on without an error, so a machine that builds all day would stand still with it. See
/// section 20 of `docs/platform-behavior.md`.
///
/// # Errors
///
/// Fails if the system does not say it.
pub(super) fn is_short(_: &Path) -> Result<bool, Error> {
    let name = "kern.memorystatus_vm_pressure_level";
    let output = spawn::output(Command::new("/usr/sbin/sysctl").args(["-n", name]))
        .map_err(|error| Error::failed("could not run /usr/sbin/sysctl", error))?;
    is_critical(&String::from_utf8_lossy(&output.stdout))
}

/// Whether `level` is that for memory that is as good as used up. 1 is normal, and 2 is a warning.
fn is_critical(level: &str) -> Result<bool, Error> {
    let number: Option<u32> = level.trim().parse().ok();
    number
        .map(|level| level >= 4)
        .ok_or_else(|| Error::other(format!("sysctl said {level:?} about the memory")))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{is_critical, is_short};

    #[test]
    fn this_machine_says_whether_its_memory_is_short() {
        is_short(Path::new("/")).unwrap();
    }

    #[test]
    fn a_warning_is_not_yet_short() {
        for (level, short) in [("1\n", false), ("2\n", false), ("4\n", true)] {
            assert_eq!(is_critical(level).unwrap(), short, "{level}");
        }
        assert_eq!(
            is_critical("").unwrap_err().to_string(),
            "sysctl said \"\" about the memory"
        );
    }
}
