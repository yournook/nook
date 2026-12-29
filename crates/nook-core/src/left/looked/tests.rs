use std::cell::Cell;

use tokio::time::Instant;

use super::*;

fn process() -> LeftProcess {
    LeftProcess {
        pid: 7,
        command: "one".to_owned(),
        started: Some("then".to_owned()),
    }
}

/// What nobody could read is never taken for an environment that names no task.
#[tokio::test(start_paused = true)]
async fn an_environment_that_cannot_be_read_is_asked_for_again_and_never_taken_for_none() {
    type Answer = fn() -> io::Result<String>;
    let shown: Answer = || Ok("A=1".to_owned());
    let empty: Answer = || Ok(String::new());
    let fails: Answer = || Err(io::Error::other("too many open files"));
    let refused: Answer = || Err(io::ErrorKind::PermissionDenied.into());
    // Whether it is asked for the environment, whether the system can lack it, what it says the first
    // time and then, how often it is asked, and what is known then.
    for (shows, can_lack, first, then, times, environment, is_whole) in [
        (true, true, shown, fails, 1, "A=1", true),
        (true, false, shown, fails, 1, "A=1", true),
        (true, true, fails, shown, 2, "A=1", true),
        (true, false, fails, shown, 2, "A=1", true),
        (true, false, fails, fails, 3, "", false),
        // As in the middle of `exec`, or for good.
        (true, true, empty, shown, 2, "A=1", true),
        (true, true, empty, empty, 3, "", true),
        // macOS never shows that of its own programs.
        (true, false, empty, shown, 1, "", true),
        // Of another user.
        (true, true, refused, shown, 1, "", true),
        // Right before a signal, nobody waits for it.
        (false, true, empty, shown, 1, "", true),
        (false, true, fails, shown, 1, "", true),
    ] {
        let asked = Cell::new(0);
        let start = Instant::now();
        let look = || {
            asked.set(asked.get() + 1);
            let answer = if asked.get() == 1 { first() } else { then() };
            std::future::ready(Some((process(), answer)))
        };

        let looked = look_whole(shows, can_lack, look).await.unwrap();

        let case = format!("{shows} {can_lack} {:?} {:?}", first(), then());
        assert_eq!(looked.running.process, process(), "{case}");
        assert_eq!(looked.running.environment, environment, "{case}");
        assert_eq!(looked.is_whole, is_whole, "{case}");
        assert_eq!(asked.get(), times, "{case}");
        assert_eq!(start.elapsed(), PAUSE * (times - 1), "{case}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_process_that_ends_while_it_is_looked_at_is_not_there() {
    let asked = Cell::new(0);
    let look = || {
        asked.set(asked.get() + 1);
        let fails = || Err(io::Error::other("no such process"));
        std::future::ready((asked.get() == 1).then(|| (process(), fails())))
    };
    assert!(look_whole(true, true, look).await.is_none());
    assert_eq!(asked.get(), 2);
}
