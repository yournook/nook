//! What a script waits with. Each one looks whether the test is still there, whose ID is the first
//! argument, and ends with code 1 if not. It starts no process.

use std::fs::metadata;
use std::io::stdin;
use std::process::exit;
use std::thread::sleep;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rustix::process::{Pid, test_kill_process};
use rustix::termios::tcgetwinsize;

use crate::{fail, say};

/// The process of the test that a script belongs to.
#[derive(Clone, Copy)]
pub(crate) struct Test(Pid);

impl Test {
    pub(crate) fn of(id: &str) -> Self {
        let id = id.parse().ok().filter(|id| *id > 1).and_then(Pid::from_raw);
        Self(id.unwrap_or_else(|| fail("the first argument is not the ID of the test")))
    }

    pub(crate) fn is_there(self) -> bool {
        test_kill_process(self.0).is_ok()
    }

    /// Goes on once `is_over`, and ends this process if the test is gone before.
    pub(crate) fn wait_until(self, is_over: impl Fn() -> bool) {
        while !is_over() {
            if !self.is_there() {
                exit(1);
            }
            sleep(Duration::from_millis(20));
        }
    }
}

/// `wait <test> <for what> [argument ...]`
pub(crate) fn run(args: &[String]) {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let [test, args @ ..] = &args[..] else {
        fail("wait needs the ID of the test");
    };
    let test = Test::of(test);
    let number = |text: &str| -> u64 { text.parse().unwrap_or_else(|error| fail(error)) };
    match args {
        ["exists", path] => test.wait_until(|| metadata(path).is_ok()),
        ["gone", path] => test.wait_until(|| metadata(path).is_err()),
        ["written", path] => test.wait_until(|| metadata(path).is_ok_and(|it| it.len() > 0)),
        ["smaller", path, bytes] => {
            let bytes = number(bytes);
            test.wait_until(|| metadata(path).map_or(true, |it| it.len() <= bytes));
        }
        ["second"] => {
            let start = now().as_secs();
            test.wait_until(|| now().as_secs() != start);
        }
        ["size", rows, columns] => {
            let expected = (number(rows), number(columns));
            test.wait_until(|| {
                let size = tcgetwinsize(stdin());
                size.is_ok_and(|it| (it.ws_row.into(), it.ws_col.into()) == expected)
            });
        }
        _ => fail(format!("cannot wait for {args:?}")),
    }
}

/// `print <test> <count> <text>`: prints the text every 0.1 seconds.
pub(crate) fn print(args: &[String]) {
    let [test, count, words] = args else {
        fail("print needs the ID of the test, how often, and a text");
    };
    let test = Test::of(test);
    for _ in 0..count.parse().unwrap_or_else(|error| fail(error)) {
        if !test.is_there() {
            exit(1);
        }
        say(words);
        sleep(Duration::from_millis(100));
    }
}

/// The time since 1970. A test can name a file with the seconds instead, to stop the clock.
pub(crate) fn now() -> Duration {
    if let Some(clock) = std::env::var_os("NOOK_FAKES_CLOCK") {
        let seconds = crate::files::read(clock).trim().parse();
        return Duration::from_secs(seconds.unwrap_or_else(|error| fail(error)));
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.unwrap_or_else(|error| fail(error))
}
