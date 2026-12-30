//! Telling one boot of the machine from another.

use std::io;

/// The ID of the current boot of the machine, which changes on every reboot.
///
/// # Errors
///
/// Returns an error if the OS does not tell.
pub fn boot_id() -> io::Result<String> {
    #[cfg(target_os = "linux")]
    let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
    #[cfg(not(target_os = "linux"))]
    let id = {
        let mut sysctl = std::process::Command::new("/usr/sbin/sysctl");
        let output = crate::system::spawn::output(sysctl.args(["-n", "kern.bootsessionuuid"]))?;
        if !output.status.success() {
            return Err(io::Error::other(format!(
                "sysctl failed: {}",
                output.status
            )));
        }
        String::from_utf8(output.stdout).map_err(io::Error::other)?
    };
    let id = id.trim();
    if id.is_empty() {
        return Err(io::Error::other("the boot ID is empty"));
    }
    Ok(id.to_owned())
}

#[cfg(test)]
mod tests;
