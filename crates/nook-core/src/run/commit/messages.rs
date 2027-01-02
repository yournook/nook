//! Whether a message of the commits of a task tells GitHub to run no checks.
//!
//! GitHub reads the bytes of the commit. Git prints the message as it takes it, which is something
//! else if the commit names an encoding or has a NUL, and an agent can write both. So this reads the
//! bytes too, and decides nothing where a program can read them in another way.

use std::fs::File;
use std::io::Write as _;
use std::os::fd::OwnedFd;
use std::thread;

use nook_protocol::pull_request::skips_ci;

use crate::Error;
use crate::repository::task_git::TaskGit;
use crate::system::spawn;

/// What is more than this is not read.
#[derive(Debug, Clone, Copy)]
pub(super) struct Most {
    pub(super) commits: usize,
    pub(super) bytes: usize,
}

impl Default for Most {
    fn default() -> Self {
        Self {
            commits: 10_000,
            bytes: 16 * 1024 * 1024,
        }
    }
}

/// Looks at every commit that the pull request brings, because a squash can have all of their
/// messages in its own. `None` if nobody can tell, and none of the others says so.
pub(super) fn tells_to_skip_ci(
    git: &TaskGit,
    base_commit: &str,
    commit: &str,
    most: Most,
) -> Result<Option<bool>, Error> {
    let (since, count) = (
        format!("{base_commit}..{commit}"),
        format!("--max-count={}", most.commits + 1),
    );
    let commits = git.git(["rev-list", &count, &since]).text()?;
    if commits.lines().count() > most.commits {
        return Ok(None);
    }
    if commits.is_empty() {
        return Ok(Some(false));
    }
    let Some(read) = read_all(git, commits, most.bytes)? else {
        return Ok(None);
    };
    let commits = split(&read).ok_or_else(|| Error::git("cat-file", "unexpected output"))?;
    let said: Vec<Option<bool>> = commits.into_iter().map(says_so).collect();
    if said.contains(&Some(true)) {
        return Ok(Some(true));
    }
    Ok((!said.contains(&None)).then_some(false))
}

/// `None` if there are more than `most` bytes.
fn read_all(git: &TaskGit, commits: String, most: usize) -> Result<Option<Vec<u8>>, Error> {
    let git = git.git(["cat-file", "--batch"]);
    let (read, mut questions) = spawn::pipe().map_err(|error| git.failed(error))?;
    let git = git.input(File::from(OwnedFd::from(read)));
    // Git answers while it is asked, and neither may wait for the other with a full pipe. If Git
    // ends first, its own error says more.
    let asks = thread::spawn(move || questions.write_all(commits.as_bytes()));
    let answers = git.bytes_up_to(most);
    let _ = asks.join();
    Ok(Some(answers?).filter(|answers| answers.len() < most))
}

/// Each commit is a line with its hash, its type, and its size, then its bytes, and a line feed.
fn split(mut answers: &[u8]) -> Option<Vec<&[u8]>> {
    let mut commits = Vec::new();
    while !answers.is_empty() {
        let end = answers.iter().position(|byte| *byte == b'\n')?;
        let (line, rest) = (&answers[..end], &answers[end + 1..]);
        let size = str::from_utf8(line).ok()?.split_once(" commit ")?.1;
        let (commit, rest) = rest.split_at_checked(size.parse().ok()?)?;
        commits.push(commit);
        answers = rest.strip_prefix(b"\n")?;
    }
    Some(commits)
}

/// `None` if it depends on who reads it.
fn says_so(commit: &[u8]) -> Option<bool> {
    let end = commit.windows(2).position(|two| two == b"\n\n");
    let (headers, message) = commit.split_at(end.unwrap_or(commit.len()));
    let message = str::from_utf8(message).ok()?;
    if skips_ci(message) {
        return Some(true);
    }
    let names_encoding = { headers.split(|byte| *byte == b'\n') }
        .filter_map(|line| line.strip_prefix(b"encoding "))
        .any(|name| !name.eq_ignore_ascii_case(b"utf-8"));
    (!names_encoding && !message.contains('\0')).then_some(false)
}

#[cfg(test)]
mod tests;
