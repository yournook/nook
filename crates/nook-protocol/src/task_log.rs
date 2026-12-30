//! What clients can tell from the lines of the log of a task.

/// What a line has in it if it reports a failure.
const FAILURES: [&[u8]; 3] = [b"FAILED", b"panicked", b"MISSED"];

/// Whether `line` of a log looks like the report of a failure.
#[must_use]
pub fn reports_failure(line: &[u8]) -> bool {
    let has = |word: &[u8]| line.windows(word.len()).any(|part| part == word);
    let is_error = line
        .get(..5)
        .is_some_and(|start| start.eq_ignore_ascii_case(b"error"));
    is_error || FAILURES.into_iter().any(has)
}
