//! Experiment 1 (#9, #18, #21): does `SIGTERM` then `SIGKILL` to a process
//! group leave no process, and what escapes the group?

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use nook_platform_experiments::{
    KillOnDrop, group_members, live_process, os_version, report, short_temp_dir, signal,
    signal_group, wait_until,
};

const EXPERIMENT: &str = "process-groups";
const DEADLINE: Duration = Duration::from_secs(10);

/// A leader that starts children in several ways and writes each one's PID to
/// a file named after the way. `sleep 600` stands in for a long-running
/// child; the test kills every process it starts.
const LEADER: &str = r#"
dir=$1
sleep 600 & echo $! > "$dir/child"
sh -c 'sleep 600 & echo $! > "$1/grandchild"; wait' sh "$dir" &
sh -c 'trap "" TERM; sleep 600 & echo $! > "$1/ignores_term"; wait' sh "$dir" &
( sleep 600 & echo $! > "$dir/double_fork" ) &
nohup sleep 600 > /dev/null 2>&1 & echo $! > "$dir/nohup"
perl -e 'use POSIX; POSIX::setsid() or die; exec "sleep", "600"' & echo $! > "$dir/setsid"
perl -e 'setpgrp(0, 0) or die; exec "sleep", "600"' & echo $! > "$dir/setpgid"
touch "$dir/ready"
wait
"#;

/// The ways a child is started, and whether it stays in the leader's group.
const WAYS: [(&str, bool); 7] = [
    ("child", true),
    ("grandchild", true),
    ("ignores_term", true),
    ("double_fork", true),
    ("nohup", true),
    ("setsid", false),
    ("setpgid", false),
];

fn read_pids(dir: &Path) -> BTreeMap<&'static str, u32> {
    WAYS.iter()
        .map(|(way, _)| {
            let text = fs::read_to_string(dir.join(way)).expect("the PID file should exist");
            (
                *way,
                text.trim().parse().expect("the PID file should hold a PID"),
            )
        })
        .collect()
}

#[test]
fn term_then_kill_to_the_group_leaves_only_processes_that_left_it() {
    report(EXPERIMENT, &format!("os: {}", os_version()));
    let dir = short_temp_dir();
    let mut leader = Command::new("sh")
        .args(["-c", LEADER, "sh"])
        .arg(dir.path())
        .stdin(Stdio::null())
        .process_group(0)
        .spawn()
        .expect("the leader should start");
    let pgid = leader.id();
    let mut cleanup = KillOnDrop {
        groups: vec![pgid],
        pids: Vec::new(),
    };

    wait_until(DEADLINE, "the leader to start its children", || {
        dir.path().join("ready").exists().then_some(())
    });
    let pids = read_pids(dir.path());
    cleanup.pids.extend(pids.values());
    // `setsid` and `setpgrp` run in the child after its PID was written, so
    // wait until they have moved it out of the group.
    wait_until(DEADLINE, "the escaping children to leave the group", || {
        let left = WAYS
            .iter()
            .filter(|(_, stays)| !stays)
            .all(|(way, _)| live_process(pids[way]).is_some_and(|process| process.pgid != pgid));
        left.then_some(())
    });
    for (way, stays) in WAYS {
        let process = live_process(pids[way]).expect("every child should be alive");
        report(
            EXPERIMENT,
            &format!(
                "{way}: in the leader's group = {}, leads its own group = {}",
                process.pgid == pgid,
                process.pgid == process.pid
            ),
        );
        assert_eq!(process.pgid == pgid, stays, "{way}: {process:?}");
    }

    signal_group(pgid, "TERM");
    let after_term = wait_until(
        DEADLINE,
        "SIGTERM to stop every process but the one that ignores it",
        || {
            let members = group_members(pgid);
            let others = members
                .iter()
                .filter(|&&pid| pid != pids["ignores_term"])
                .count();
            // The shell that ignores SIGTERM and its `sleep` remain.
            (members.contains(&pids["ignores_term"]) && others <= 1).then_some(members)
        },
    );
    report(
        EXPERIMENT,
        &format!(
            "after SIGTERM, {} processes remain in the group",
            after_term.len()
        ),
    );

    signal_group(pgid, "KILL");
    wait_until(DEADLINE, "SIGKILL to empty the group", || {
        group_members(pgid).is_empty().then_some(())
    });
    leader.wait().expect("the leader should be reaped");
    report(EXPERIMENT, "after SIGKILL, no process remains in the group");

    for (way, stays) in WAYS {
        let alive = live_process(pids[way]).is_some();
        report(
            EXPERIMENT,
            &format!("{way}: alive after SIGKILL to the group = {alive}"),
        );
        assert_eq!(alive, !stays, "{way}");
        if alive {
            signal(pids[way], "KILL");
        }
    }
}
