use std::collections::BTreeMap;
use std::fs;
use std::process::Command;
use std::time::Duration;

use nook_platform_experiments::{
    KillOnDrop, TerminalSession, live_process, live_processes_in_session, os_version, report,
    session_of, state_of, term_group,
};
use nook_test_support::{
    TempHome, kill_process_group, live_processes_in_group, run_until_stopped, wait_until,
};

const EXPERIMENT: &str = "terminal-leftovers";
const DEADLINE: Duration = Duration::from_secs(10);

/// An agent with a child and a shell with job control. Each process writes its
/// PID to a file named after it. `$runs` runs until it is stopped.
const AGENT: &str = r#"
dir=$1
eval "$runs" & echo $! > "$dir/child"
bash -c '
    set -m
    eval "$runs" & echo $! > "$1/background_job"
    (trap "" HUP; eval "$runs") & echo $! > "$1/job_ignoring_hup"
    sh -c "kill -STOP \$\$; eval \"\$runs\"" & echo $! > "$1/stopped_job"
    perl -e "use POSIX; fork and exit; POSIX::setsid() or die; print \$\$; close STDOUT; exec \$ENV{runs}" > "$1/setsid" &
    sh -c "echo \$\$ > \"\$1/foreground_job\"; eval \"\$runs\"" sh "$1"
    exit
' bash "$dir"
exit
"#;

const NAMES: [&str; 6] = [
    "child",
    "background_job",
    "job_ignoring_hup",
    "stopped_job",
    "foreground_job",
    "setsid",
];

/// The processes that neither the group's signals nor the hangup stop.
const LEFT: [&str; 3] = ["background_job", "job_ignoring_hup", "setsid"];

fn alive(pids: &BTreeMap<&'static str, u32>) -> Vec<&'static str> {
    NAMES
        .into_iter()
        .filter(|name| live_process(pids[name]).is_some())
        .collect()
}

#[tokio::test]
async fn jobs_survive_the_group_and_the_terminal_but_are_found_by_session() {
    report(EXPERIMENT, &format!("os: {}", os_version()));
    let dir = TempHome::new();
    let mut agent = Command::new("sh");
    agent.args(["-c", AGENT, "sh"]).arg(dir.path());
    agent.env("runs", format!("exec {}", run_until_stopped()));
    let mut session = TerminalSession::start(agent, 24, 80);
    let sid = session.sid;

    let pids: BTreeMap<&str, u32> = NAMES
        .into_iter()
        .map(|name| {
            let pid = wait_until(DEADLINE, || {
                let text = fs::read_to_string(dir.path().join(name))
                    .map_err(|error| format!("{name}: {error}"))?;
                text.trim()
                    .parse()
                    .map_err(|error| format!("{name}: {error}: {text:?}"))
            });
            (name, pid)
        })
        .collect();
    let _cleanup = KillOnDrop {
        groups: Vec::new(),
        pids: pids.values().copied().collect(),
    };
    wait_until(DEADLINE, || {
        if state_of(pids["stopped_job"]).starts_with('T') {
            Ok(())
        } else {
            Err("the stopped job still runs")
        }
    });
    for (name, pid) in &pids {
        let process = live_process(*pid).expect("every process should be alive");
        let in_group = process.pgid == sid;
        let in_session = session_of(*pid) == Some(sid);
        report(
            EXPERIMENT,
            &format!("{name}: in the agent's group = {in_group}, in its session = {in_session}"),
        );
        assert_eq!(in_group, *name == "child", "{name}");
        assert_eq!(in_session, *name != "setsid", "{name}");
    }

    term_group(sid);
    kill_process_group(sid);
    session.wait(DEADLINE).await;
    let wait_for_left = |when: &str| {
        wait_until(DEADLINE, || match alive(&pids) {
            left if left == LEFT => Ok(()),
            left => Err(format!("{when}: {left:?}")),
        });
        report(EXPERIMENT, &format!("alive after {when}: {LEFT:?}"));
    };
    wait_for_left("SIGTERM and SIGKILL to the agent's group");
    assert_eq!(live_processes_in_group(sid), Vec::<u32>::new());

    session.close_terminal();
    wait_for_left("the terminal closed");

    let mut found: Vec<u32> = live_processes_in_session(sid)
        .iter()
        .map(|process| process.pid)
        .collect();
    found.sort_unstable();
    let mut expected = vec![pids["background_job"], pids["job_ignoring_hup"]];
    expected.sort_unstable();
    assert_eq!(found, expected);
    report(
        EXPERIMENT,
        "getsid still finds both jobs by the ID of the dead agent, but not the setsid process",
    );

    for process in live_processes_in_session(sid) {
        kill_process_group(process.pgid);
    }
    wait_until(DEADLINE, || match live_processes_in_session(sid) {
        left if left.is_empty() => Ok(()),
        left => Err(left),
    });
    assert_eq!(alive(&pids), ["setsid"]);
    report(
        EXPERIMENT,
        "after SIGKILL to each group found, only the setsid process is left",
    );
}
