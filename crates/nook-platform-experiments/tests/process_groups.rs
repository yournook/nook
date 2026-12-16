use std::collections::BTreeMap;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use nook_platform_experiments::{
    KillOnDrop, Signal, group_members, live_process, os_version, report, short_temp_dir, signal,
    signal_group, wait_until,
};

const EXPERIMENT: &str = "process-groups";
const DEADLINE: Duration = Duration::from_secs(10);

/// Starts a child in each of the ways in `WAYS`, and writes its PID to a file
/// named after the way.
const LEADER: &str = r#"
dir=$1
sleep 600 & echo $! > "$dir/child"
sh -c 'sleep 600 & echo $! > "$1/grandchild"; wait' sh "$dir" &
sh -c 'trap "" TERM; echo $$ > "$1/ignores_term_shell"; sleep 600 & echo $! > "$1/ignores_term"; wait' sh "$dir" &
( sleep 600 & echo $! > "$dir/double_fork" ) &
nohup sleep 600 > /dev/null 2>&1 & echo $! > "$dir/nohup"
perl -e 'use POSIX; POSIX::setsid() or die; exec "sleep", "600"' & echo $! > "$dir/setsid"
perl -e 'setpgrp(0, 0) or die; exec "sleep", "600"' & echo $! > "$dir/setpgid"
touch "$dir/ready"
wait
"#;

struct Way {
    name: &'static str,
    stays_in_group: bool,
}

const WAYS: [Way; 7] = [
    Way {
        name: "child",
        stays_in_group: true,
    },
    Way {
        name: "grandchild",
        stays_in_group: true,
    },
    Way {
        name: "ignores_term",
        stays_in_group: true,
    },
    Way {
        name: "double_fork",
        stays_in_group: true,
    },
    Way {
        name: "nohup",
        stays_in_group: true,
    },
    Way {
        name: "setsid",
        stays_in_group: false,
    },
    Way {
        name: "setpgid",
        stays_in_group: false,
    },
];

fn read_pid(dir: &Path, name: &str) -> u32 {
    let text = fs::read_to_string(dir.join(name)).expect("the PID file should exist");
    text.trim().parse().expect("the PID file should hold a PID")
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
    let pids: BTreeMap<&str, u32> = WAYS
        .iter()
        .map(|way| (way.name, read_pid(dir.path(), way.name)))
        .collect();
    let ignores_term_shell = read_pid(dir.path(), "ignores_term_shell");
    cleanup.pids.extend(pids.values());
    wait_until(
        DEADLINE,
        "setsid and setpgid to move their children out of the group",
        || {
            let left = WAYS.iter().filter(|way| !way.stays_in_group).all(|way| {
                live_process(pids[way.name]).is_some_and(|process| process.pgid != pgid)
            });
            left.then_some(())
        },
    );
    for way in &WAYS {
        let process = live_process(pids[way.name]).expect("every child should be alive");
        report(
            EXPERIMENT,
            &format!(
                "{}: in the leader's group = {}, leads its own group = {}",
                way.name,
                process.pgid == pgid,
                process.pgid == process.pid
            ),
        );
        assert_eq!(
            process.pgid == pgid,
            way.stays_in_group,
            "{}: {process:?}",
            way.name
        );
    }

    signal_group(pgid, Signal::Term);
    let mut survivors = vec![ignores_term_shell, pids["ignores_term"]];
    survivors.sort_unstable();
    wait_until(
        DEADLINE,
        "SIGTERM to stop every process but the shell that ignores it and its child",
        || {
            let mut members = group_members(pgid);
            members.sort_unstable();
            (members == survivors).then_some(())
        },
    );
    report(
        EXPERIMENT,
        "after SIGTERM, only the shell that ignores SIGTERM and its child remain in the group",
    );

    signal_group(pgid, Signal::Kill);
    wait_until(DEADLINE, "SIGKILL to empty the group", || {
        group_members(pgid).is_empty().then_some(())
    });
    leader.wait().expect("the leader should be reaped");
    report(EXPERIMENT, "after SIGKILL, no process remains in the group");

    for way in &WAYS {
        let alive = live_process(pids[way.name]).is_some();
        report(
            EXPERIMENT,
            &format!("{}: alive after SIGKILL to the group = {alive}", way.name),
        );
        assert_eq!(alive, !way.stays_in_group, "{}", way.name);
        if alive {
            signal(pids[way.name], Signal::Kill);
        }
    }
}
