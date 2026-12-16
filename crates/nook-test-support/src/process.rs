use std::process::Command;

/// Returns the pids of the processes in process group `pgid` that are still
/// alive. Zombies, which have exited and only wait to be reaped, are left out.
///
/// # Panics
///
/// Panics if `ps` cannot run.
#[must_use]
pub fn live_processes_in_group(pgid: u32) -> Vec<u32> {
    let output = Command::new("ps")
        .args(["-A", "-o", "pid=", "-o", "pgid=", "-o", "stat="])
        .output()
        .expect("ps should run");
    assert!(
        output.status.success(),
        "ps failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut columns = line.split_whitespace();
            let process: u32 = columns.next()?.parse().ok()?;
            let group: u32 = columns.next()?.parse().ok()?;
            let state = columns.next()?;
            (group == pgid && !state.starts_with('Z')).then_some(process)
        })
        .collect()
}

/// Sends `SIGKILL` to every process in process group `pgid`. Does nothing if
/// the group is already gone.
///
/// # Panics
///
/// Panics if `kill` cannot run.
pub fn kill_process_group(pgid: u32) {
    Command::new("kill")
        .args(["-s", "KILL", "--"])
        .arg(format!("-{pgid}"))
        .output()
        .expect("kill should run");
}
