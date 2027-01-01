//! Whether a gate that passed ran no test, from the exact words of a known runner. In doubt, it is
//! not said: to be wrong about every task is worse than to miss one.
//!
//! A runner such as nextest fails by itself if it finds no test. Of pytest, Jest, and Vitest, a run
//! that skipped every test passes.

use std::fs;
use std::io;

use nook_protocol::text::plain;

use crate::records::task_log::LogFiles;

/// The output of a gate that ran no test is short.
const LONGEST: u64 = 1024 * 1024;

const RAN: [&str; 8] = [
    "passed", "pass", "passing", "failed", "failing", "measured", "xfailed", "xpassed",
];

pub(super) fn ran_no_test(log: &LogFiles) -> io::Result<bool> {
    let mut output = TestOutput::default();
    for path in [&log.stdout, &log.stderr] {
        if fs::metadata(path)?.len() > LONGEST {
            return Ok(false);
        }
        output.read(&String::from_utf8_lossy(&fs::read(path)?));
    }
    Ok(output.ran_no_test())
}

#[derive(Debug, Default)]
struct TestOutput {
    has_run: bool,
    ran_none: bool,
    binaries: usize,
    doctests: usize,
    empty: usize,
}

impl TestOutput {
    fn read(&mut self, text: &str) {
        for line in plain(text).lines().map(str::trim) {
            let words: Vec<&str> = line.split_whitespace().collect();
            match words[..] {
                ["Running", .., path] if in_parentheses(path) => self.binaries += 1,
                ["Doc-tests", _] => self.doctests += 1,
                _ => match ran_tests(line, &words) {
                    Some(true) => self.has_run = true,
                    Some(false) => self.ran_none = true,
                    None if line.starts_with("test result: ok. 0 passed;") => self.empty += 1,
                    None => {}
                },
            }
        }
    }

    /// A test binary with a harness of its own can say something else than the others, so each has
    /// to say that it ran none. Doctests alone do not count: most crates have none.
    fn ran_no_test(&self) -> bool {
        !self.has_run
            && (self.ran_none || self.binaries > 0)
            && self.empty >= self.binaries + self.doctests
    }
}

/// `None` if `line` says neither that a test ran nor that none did.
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
        // RSpec. A pending example can have run.
        [
            (all, "example" | "examples"),
            (_, "failure" | "failures"),
            ..,
        ] => Some(all > 0),
        // Minitest, Rails, and test-unit
        [(all, "runs" | "tests"), (_, "assertions"), ref rest @ ..] => {
            let is_skipped = |kind| matches!(kind, "skips" | "omissions");
            let skipped = rest.iter().filter(|(_, kind)| is_skipped(*kind));
            Some(all > skipped.map(|(count, _)| count).sum())
        }
        _ => None,
    }
}

/// `tests` is a text such as `2 skipped, 2 total`.
fn all_skipped(tests: &str) -> Option<bool> {
    let counts = counts(tests)?;
    let is_skipped = |kind| matches!(kind, "skipped" | "todo");
    let is_no_test = |kind| matches!(kind, "deselected" | "warning" | "warnings" | "total");
    let none_ran = { counts.iter() }.all(|(_, kind)| is_skipped(*kind) || is_no_test(*kind))
        && counts.iter().any(|(_, kind)| is_skipped(*kind));
    none_ran.then_some(false)
}

/// `None` if `text` has anything else than counts, as in `2 runs, 0 skips`.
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
