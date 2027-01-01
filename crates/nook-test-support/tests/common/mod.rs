#![allow(dead_code, reason = "each test binary uses a part of this module")]

use std::path::Path;
use std::process::{Command, Output};

use nook_test_support::{isolate_git, kill_process_group};

/// A block has 512 or 1024 bytes, which depends on the shell. A write beyond `blocks` ends the
/// program while it has the file open, so what a test could read at that moment stays there.
pub fn with_small_files(program: &Path, blocks: u32) -> Command {
    let mut command = Command::new("/bin/sh");
    isolate_git(&mut command)
        .arg("-c")
        .arg(format!("ulimit -f {blocks} && exec \"$0\" \"$@\""))
        .arg(program);
    command
}

/// Changing the environment of a running test is unsafe in Rust, so a test that needs another one
/// runs a test of the same binary in a child that has it. The inner test returns early when it is
/// not run this way. `UPDATE_GOLDEN` is removed unless `configure` sets it.
pub fn run_test_in_child(name: &str, configure: impl FnOnce(&mut Command)) -> Output {
    let mut command = Command::new(std::env::current_exe().expect("test binary should be known"));
    command
        .args([name, "--exact", "--nocapture"])
        .env_remove("UPDATE_GOLDEN");
    configure(&mut command);
    let output = command.output().expect("test binary should run");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("running 1 test"),
        "the inner test {name} did not run\n{stdout}"
    );
    output
}

pub fn assert_child_passed(output: &Output) {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    assert!(stdout.contains("1 passed"), "{stdout}\n{stderr}");
}

/// A failed assertion then leaves nothing running.
pub struct KillOnDrop(pub u32);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        kill_process_group(self.0);
    }
}
