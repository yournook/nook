use nook_test_support::TempHome;

use super::*;
use crate::system::supervisor::Joining;
use crate::system::supervisor::git_group::in_group;

/// Otherwise a step would wait for a `ps` that hangs, whatever its limit is.
#[test]
fn a_process_is_looked_at_in_the_group_of_the_step() {
    let home = TempHome::new();
    let own = std::process::id();
    assert!(process_now(own).is_some());
    // A group without a process. Nobody can join it.
    let nobody = 0x3fff_fff0;
    let group = (Joining::of(nobody), nobody);
    let looked = in_group(group, home.path(), || process_now(own));
    assert_eq!(looked, None);
}

/// It would be another one after the user has changed the time zone.
#[tokio::test]
async fn the_start_of_a_process_is_in_utc() {
    let own = std::process::id().to_string();
    let listed = output_of("/bin/ps", &["-o", COLUMNS, "-p", &own]).await;
    let started = process(&listed.unwrap()).unwrap().started.unwrap();

    let mut date = std::process::Command::new("/bin/ps");
    date.args(["-o", "lstart=", "-p", &own]);
    date.env("LC_ALL", "C").env("TZ", "UTC0");
    let expected = crate::system::spawn::output(&mut date).unwrap().stdout;
    let expected = String::from_utf8(expected).unwrap();
    let expected: Vec<_> = expected.split_whitespace().collect();
    assert_eq!(started, expected.join(" "));
}

#[test]
fn a_line_of_ps_has_the_start_and_the_command_with_its_spaces() {
    let line = "  42 Ss   Fri Dec  5 09:01:02 2026     serve  --port 1 ";
    let expected = LeftProcess {
        pid: 42,
        command: "serve  --port 1".to_owned(),
        started: Some("Fri Dec 5 09:01:02 2026".to_owned()),
    };
    assert_eq!(process(line), Some(expected));
    assert_eq!(process(&line.replace("Ss", "Z ")), None);
}

#[test]
fn the_list_has_each_process_that_has_not_exited_with_its_group() {
    let listed = listed_in("    1     1 Ss  \n 4243  4242 S+\n 4244  4242 Z   \n").unwrap();
    let listed: Vec<_> = listed.iter().map(|it| (it.id, it.group)).collect();
    assert_eq!(listed, [(1, 1), (4243, 4242)]);

    for broken in ["4242 4242", "4242", "ps: failed", "", "4242 S S"] {
        let printed = format!("1 1 Ss\n{broken}\n");
        assert!(listed_in(&printed).is_err(), "{broken:?}");
    }
}

#[test]
fn the_environment_comes_after_the_same_command_and_no_other_one() {
    let process = LeftProcess {
        pid: 42,
        command: "serve --port 1".to_owned(),
        started: None,
    };
    for (whole, environment) in [
        ("  serve --port 1 A=1 B=2\n", Some("A=1 B=2")),
        // Of a program of macOS itself.
        ("serve --port 1\n", Some("")),
        // It has started another program, or has ended.
        ("other A=1\n", None),
        ("", None),
    ] {
        let found = environment_in(whole, &process);
        assert_eq!(found.as_deref(), environment, "{whole:?}");
    }
}

#[test]
fn each_open_file_has_the_process_and_the_mark() {
    // Process 8 has a named pipe twice, and a socket, which has no number. 9 has another one, a
    // file with the number of the first one, and something of which the type is not known.
    let files = "p8\nf3\ntFIFO\ni7\nf4\ntFIFO\ni7\nf5\ntunix\n\
                 p9\nf3\ntFIFO\ni8\nf4\ntREG\ni7\nf5\ntFIFO\ni9\nf6\ni7\n";

    let found: Vec<_> = marks(files).collect();

    let found: Vec<_> = found.iter().map(|(id, mark)| (*id, &**mark)).collect();
    let expected = [
        (8, "fifo:[7]"),
        (8, "fifo:[7]"),
        (9, "fifo:[8]"),
        (9, "fifo:[9]"),
    ];
    assert_eq!(found, expected);
}

/// A step must not fail because the directory is gone.
#[test]
fn a_pipe_has_a_mark_of_its_own_and_none_if_there_can_be_no_file() {
    let home = nook_test_support::TempHome::new();
    let name = home.path().join("pipe");
    // Left by a daemon that was killed before it could delete it.
    std::fs::write(&name, "").unwrap();
    let [(one, _first), (two, _second)] = [(); 2].map(|()| trace_pipe(&name).unwrap());
    assert_ne!(mark_of(&one).unwrap(), mark_of(&two).unwrap());
    assert!(!name.exists());

    let (reader, _writer) = trace_pipe(&home.path().join("gone/pipe")).unwrap();
    mark_of(&reader).unwrap_err();
}

#[tokio::test]
async fn a_pipe_is_held_by_whoever_has_it_open() {
    let home = nook_test_support::TempHome::new();
    let (reader, writer) = trace_pipe(&home.path().join("pipe")).unwrap();
    let mark = mark_of(&reader).unwrap();
    let own = std::process::id();
    let are_held = async || {
        let of = |ids: &[u32], mark| {
            let ids = ids.to_vec();
            Asked { ids, mark }
        };
        // One call answers for each by itself.
        let asked = vec![
            of(&[1, own], &*mark),
            of(&[1], &mark),
            of(&[own], "fifo:[0]"),
        ];
        let answers = are_held(asked).await.into_iter();
        answers.map(Result::unwrap).collect::<Vec<_>>()
    };
    assert_eq!(are_held().await, [true, false, false]);
    drop((reader, writer));
    assert_eq!(are_held().await, [false; 3]);
}
