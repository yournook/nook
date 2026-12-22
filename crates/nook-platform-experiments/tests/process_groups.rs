use std::collections::BTreeMap;
use std::fs;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use nook_platform_experiments::{
    KillOnDrop, Signal, live_process, os_version, report, signal, term_group,
};
use nook_test_support::{
    TempHome, kill_process_group, live_processes_in_group, run_until_stopped, wait_until,
};

const EXPERIMENT: &str = "process-groups";
const DEADLINE: Duration = Duration::from_secs(10);

/// Starts a child in each of the ways in `WAYS`, and writes its PID to a file
/// named after the way. `$runs` runs until it is stopped.
const LEADER: &str = r#"
dir=$1
eval "$runs" & echo $! > "$dir/child"
sh -c 'eval "$runs" & echo $! > "$1/grandchild"; wait' sh "$dir" &
sh -c 'trap "" TERM; echo $$ > "$1/ignores_term_shell"; eval "$runs" & echo $! > "$1/ignores_term"; wait' sh "$dir" &
( eval "$runs" & echo $! > "$dir/double_fork" ) &
nohup sh -c "$runs" > /dev/null 2>&1 & echo $! > "$dir/nohup"
perl -e 'use POSIX; POSIX::setsid() or die; exec $ENV{runs}' & echo $! > "$dir/setsid"
perl -e 'setpgrp(0, 0) or die; exec $ENV{runs}' & echo $! > "$dir/setpgid"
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

/// Waits until the PID file `name` is written. The background children write
/// theirs in any order, and a file exists for a moment before it has its PID.
fn read_pid(dir: &Path, name: &str) -> u32 {
    wait_until(DEADLINE, || {
        let text =
            fs::read_to_string(dir.join(name)).map_err(|error| format!("{name}: {error}"))?;
        text.trim()
            .parse()
            .map_err(|error| format!("{name}: {error}: {text:?}"))
    })
}

#[test]
fn term_then_kill_to_the_group_leaves_only_processes_that_left_it() {
    report(EXPERIMENT, &format!("os: {}", os_version()));
    let dir = TempHome::new();
    let mut leader = Command::new("sh")
        .args(["-c", LEADER, "sh"])
        .arg(dir.path())
        .env("runs", format!("exec {}", run_until_stopped()))
        .stdin(Stdio::null())
        .process_group(0)
        .spawn()
        .expect("the leader should start");
    let pgid = leader.id();
    let mut cleanup = KillOnDrop {
        groups: vec![pgid],
        pids: Vec::new(),
    };

    let pids: BTreeMap<&str, u32> = WAYS
        .iter()
        .map(|way| (way.name, read_pid(dir.path(), way.name)))
        .collect();
    let ignores_term_shell = read_pid(dir.path(), "ignores_term_shell");
    cleanup.pids.extend(pids.values());
    wait_until(DEADLINE, || {
        let not_out: Vec<&str> = WAYS
            .iter()
            .filter(|way| !way.stays_in_group)
            .filter(|way| live_process(pids[way.name]).is_none_or(|process| process.pgid == pgid))
            .map(|way| way.name)
            .collect();
        if not_out.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "these children of setsid and setpgid are not alive outside the group: {not_out:?}"
            ))
        }
    });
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

    term_group(pgid);
    let mut survivors = vec![ignores_term_shell, pids["ignores_term"]];
    survivors.sort_unstable();
    wait_until(DEADLINE, || {
        let mut members = live_processes_in_group(pgid);
        members.sort_unstable();
        if members == survivors {
            Ok(())
        } else {
            Err(format!(
                "SIGTERM should stop every process but the shell that ignores it and its child \
                 {survivors:?}; the group has {members:?}"
            ))
        }
    });
    report(
        EXPERIMENT,
        "after SIGTERM, only the shell that ignores SIGTERM and its child remain in the group",
    );

    kill_process_group(pgid);
    wait_until(DEADLINE, || {
        match live_processes_in_group(pgid).as_slice() {
            [] => Ok(()),
            members => Err(format!("SIGKILL has not emptied the group: {members:?}")),
        }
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
