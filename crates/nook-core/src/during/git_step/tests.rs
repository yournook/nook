use std::process::Child;

use tokio::time::{sleep, timeout};

use super::*;

/// Ends it also if the test panics.
struct Leader(Child);

impl Drop for Leader {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Leader {
    fn has_ended(&mut self) -> bool {
        self.0.try_wait().unwrap().is_some()
    }

    /// Whether it has become the program that only stays.
    fn stays(&self) -> bool {
        let mut ps = std::process::Command::new("ps");
        ps.args(["-o", "args=", "-p", &self.0.id().to_string()]);
        let shown = spawn::output(&mut ps).unwrap().stdout;
        let shown = String::from_utf8(shown).unwrap();
        LEADER.contains(&format!("exec {};", shown.trim()))
    }
}

/// Git can go on without the daemon, and only the leader proves to the next one that the group is
/// that of git.
#[tokio::test]
async fn the_leader_ends_with_the_work_and_stays_if_the_daemon_is_gone() {
    for is_done in [true, false] {
        let (read, mut open) = spawn::pipe().unwrap();
        let mut command = std::process::Command::new("/bin/sh");
        command.args(["-c", LEADER]);
        command.stdin(Stdio::null()).stdout(read);
        let mut leader = Leader(spawn::spawn_blocking(&mut command).unwrap());

        if is_done {
            open.write_all(b"\n").unwrap();
        }
        drop(open);

        let settled = async {
            while !leader.has_ended() && !leader.stays() {
                sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(Duration::from_mins(1), settled).await.unwrap();
        assert_eq!(leader.has_ended(), is_done);
        if !is_done {
            // The next daemon does not have to kill it.
            let id = rustix::process::Pid::from_child(&leader.0);
            rustix::process::kill_process(id, rustix::process::Signal::TERM).unwrap();
            let ended = async {
                while !leader.has_ended() {
                    sleep(Duration::from_millis(10)).await;
                }
            };
            timeout(Duration::from_mins(1), ended).await.unwrap();
        }
    }
}
