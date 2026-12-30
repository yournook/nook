//! Whether a gate that passed ran no test, from what it printed.
//!
//! Only the exact words of a known runner say so, and only if none in the same output ran one.
//! In doubt, it is not said: to be wrong about every task is worse than to miss one.
//!
//! It knows no words of a runner that fails by itself if it finds no test, such as nextest. Of
//! pytest, Jest, and Vitest, it knows those of a run that skipped every test, which passes.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};

use nook_protocol::text::plain;

use crate::records::task_log::{CUT, LogFiles};

/// No runner says how many tests it ran in a line of this many bytes.
const LONGEST_LINE: u64 = 4096;

/// What comes after the number of tests that ran, or that ran with this result.
const RAN: [&str; 8] = [
    "passed", "pass", "passing", "failed", "failing", "measured", "xfailed", "xpassed",
];

/// Whether the gate with this `log` ran no test. Reads no more than what it needs to know.
///
/// # Errors
///
/// Fails if the log cannot be read.
pub(super) fn ran_no_test(log: &LogFiles) -> io::Result<bool> {
    let mut output = TestOutput::default();
    for path in [&log.stdout, &log.stderr] {
        let mut file = BufReader::new(File::open(path)?);
        let mut line = Vec::new();
        while !output.may_have_run {
            line.clear();
            let read = file.by_ref().take(LONGEST_LINE);
            if { read }.read_until(b'\n', &mut line)? == 0 {
                break;
            }
            if line.ends_with(b"\n") || (line.len() as u64) < LONGEST_LINE {
                output.read(&String::from_utf8_lossy(&line));
            } else {
                file.skip_until(b'\n')?;
            }
        }
    }
    Ok(output.ran_no_test())
}

/// What the lines of an output said so far.
#[derive(Debug, Default)]
struct TestOutput {
    /// A runner ran a test, or the output has no end that could tell.
    may_have_run: bool,
    /// A runner other than `cargo test` ran none.
    ran_none: bool,
    /// The test binaries that `cargo test` started.
    binaries: usize,
    /// The crates whose doctests it ran.
    doctests: usize,
    /// How many of them said that they ran no test.
    empty: usize,
}

impl TestOutput {
    fn read(&mut self, line: &str) {
        for line in plain(line).lines().map(str::trim) {
            let words: Vec<&str> = line.split_whitespace().collect();
            match words[..] {
                ["Running", .., path] if in_parentheses(path) => self.binaries += 1,
                ["Doc-tests", _] => self.doctests += 1,
                _ => match ran_tests(line, &words) {
                    Some(true) => self.may_have_run = true,
                    Some(false) => self.ran_none = true,
                    None if line.starts_with("test result: ok. 0 passed;") => self.empty += 1,
                    None => self.may_have_run |= line == CUT.trim(),
                },
            }
        }
    }

    /// A test binary with a harness of its own can say something else than the others, so each has
    /// to say that it ran none. Doctests alone do not count: most crates have none, and a gate for
    /// them is there for the first one.
    fn ran_no_test(&self) -> bool {
        !self.may_have_run
            && (self.ran_none || self.binaries > 0)
            && self.empty >= self.binaries + self.doctests
    }
}

/// Whether a runner says in `line`, which has these `words`, that it ran a test, or that it ran
/// none. `None` if it says neither.
fn ran_tests(line: &str, words: &[&str]) -> Option<bool> {
    let number = |word: &str| word.parse::<u64>().ok();
    match *words {
        // Mocha
        ["0", "passing", time] if in_parentheses(time) => return Some(false),
        // The test runner of Node
        ["ℹ" | "#", "pass", "0"] => return Some(false),
        ["ℹ" | "#", "pass" | "todo", count] if number(count) > Some(0) => return Some(true),
        // unittest and Django
        ["Ran", count, "test" | "tests", "in", _] => return number(count).map(|count| count > 0),
        _ => {}
    }
    let ran = |pair: &[&str]| {
        let word = pair[1].trim_end_matches(|char: char| !char.is_alphanumeric());
        number(pair[0]) > Some(0) && RAN.contains(&word)
    };
    if words.windows(2).any(ran) {
        return Some(true);
    }
    // Go
    if let Some(package) = line.strip_prefix("ok  \t") {
        return Some(!package.ends_with("[no tests to run]"));
    }
    if line.starts_with("?   \t") && line.ends_with("[no test files]") {
        return Some(false);
    }
    // Jest
    if let Some(tests) = line.strip_prefix("Tests:") {
        return all_skipped(tests);
    }
    // Vitest
    if let Some((tests, _)) = { line.strip_prefix("Tests ") }.and_then(|it| it.rsplit_once(" (")) {
        return all_skipped(&tests.replace(" | ", ", "));
    }
    // pytest
    let summary = line.trim_matches(['=', ' ']);
    if let Some((tests, _)) = summary.rsplit_once(" in ") {
        return all_skipped(tests);
    }
    match counts(line)?[..] {
        // RSpec. An example that is pending can have run.
        [(0, "examples"), (0, "failures")] => Some(false),
        [(all, "example" | "examples"), (_, "failure" | "failures")] => Some(all > 0),
        [
            (all, "example" | "examples"),
            (_, "failure" | "failures"),
            (pending, "pending"),
        ] => (all > pending).then_some(true),
        // Minitest, Rails, and test-unit
        [(all, "runs" | "tests"), (_, "assertions"), ref rest @ ..] => {
            let is_skipped = |kind| matches!(kind, "skips" | "omissions");
            let skipped = rest.iter().filter(|(_, kind)| is_skipped(*kind));
            Some(all > skipped.map(|(count, _)| count).sum())
        }
        _ => None,
    }
}

/// `Some(false)` if `tests`, such as `2 skipped, 2 total`, has skipped tests and no other ones.
fn all_skipped(tests: &str) -> Option<bool> {
    let counts = counts(tests)?;
    let is_skipped = |kind| matches!(kind, "skipped" | "todo");
    let is_no_test = |kind| matches!(kind, "deselected" | "warning" | "warnings" | "total");
    let none_ran = { counts.iter() }.all(|(_, kind)| is_skipped(*kind) || is_no_test(*kind))
        && counts.iter().any(|(_, kind)| is_skipped(*kind));
    none_ran.then_some(false)
}

/// The numbers in `text` and what they count, if it has nothing else, such as `2 runs, 0 skips`.
fn counts(text: &str) -> Option<Vec<(u64, &str)>> {
    let counts = text.trim().split(", ").map(|part| {
        let (count, kind) = part.split_once(' ')?;
        Some((count.parse().ok()?, kind))
    });
    counts.collect()
}

fn in_parentheses(word: &str) -> bool {
    word.starts_with('(') && word.ends_with(')')
}

#[cfg(test)]
mod tests;
