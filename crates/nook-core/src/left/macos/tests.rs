use super::*;

/// It would be another one after the user has changed the time zone.
#[tokio::test]
async fn the_start_of_a_process_is_in_utc() {
    let own = std::process::id().to_string();
    let listed = output_of("/bin/ps", &["-o", COLUMNS, "-p", &own]).await;
    let started = process(&listed.unwrap()).unwrap().started.unwrap();

    let mut date = std::process::Command::new("/bin/ps");
    date.args(["-o", "lstart=", "-p", &own]);
    date.env("LC_ALL", "C").env("TZ", "UTC0");
    let expected = crate::spawn::output(&mut date).unwrap().stdout;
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
fn the_holders_of_a_pipe_are_told_from_those_of_other_pipes() {
    // Process 7 is Nook with the read ends of two pipes. 8 has the write end of the
    // first one twice, 9 that of the second one, and 10 a file.
    let files = "p7\nf3\nd0xa\nn->0xb\nf4\nd0xc\nn->0xd\n\
                 p8\nf10\nd0xb\nn->0xa\nf11\nd0xb\nn->0xa\n\
                 p9\nf10\nd0xd\nn->0xc\n\
                 p10\nf3\nd1,2\nn/a/file\n";

    assert_eq!(ids_of_holders(files, 7, 3), Some(vec![8]));
    assert_eq!(ids_of_holders(files, 7, 4), Some(vec![9]));
    assert_eq!(ids_of_holders(files, 7, 5), None);
    assert_eq!(ids_of_holders(files, 6, 3), None);
}
