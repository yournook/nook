use nook_protocol::commits::{FILE_HEADER, TaskCommit, name_in_header};
use nook_words::say;

/// No line of a hunk begins with it, because each has a sign or a space first.
pub(crate) const FILE: &str = "file ";

/// They say nothing to a person, or the line with the name already says it.
const NOISE: [&[u8]; 3] = [b"index ", b"--- ", b"+++ "];

/// Has one line for the header of each file, and the lines that say that it is new, deleted, or
/// binary.
pub(crate) fn readable(patch: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(patch.len());
    let mut in_header = false;
    for line in patch.split_inclusive(|&byte| byte == b'\n') {
        if let Some(names) = line.strip_prefix(FILE_HEADER) {
            in_header = true;
            if !out.is_empty() {
                out.push(b'\n');
            }
            out.extend_from_slice(FILE.as_bytes());
            out.extend_from_slice(name_in_header(names.trim_ascii_end()));
            out.push(b'\n');
            continue;
        }
        if line.starts_with(b"@@") {
            in_header = false;
        }
        if !(in_header && NOISE.iter().any(|noise| line.starts_with(noise))) {
            out.extend_from_slice(line);
        }
    }
    out
}

/// What [`readable`] has for the header of this file.
pub(crate) fn file_line(path: &str) -> Vec<u8> {
    format!("{FILE}{path}\n").into_bytes()
}

/// The `patch` is the output of `commit_patch` of `nook-core`.
pub(crate) fn commit(commit: &TaskCommit, patch: &[u8]) -> Vec<u8> {
    // The spaces keep a list in the message from looking like a patch.
    let mut out = format!("    {}\n\n", say!("commit {hash}", hash = commit.hash)).into_bytes();
    for line in commit.message.lines() {
        out.extend_from_slice(format!("    {line}\n").as_bytes());
    }
    let (counts, patch) = match patch.windows(2).position(|pair| pair == b"\n\n") {
        Some(at) if !patch.starts_with(FILE_HEADER) => (&patch[..=at], &patch[at + 2..]),
        _ => (patch, &b""[..]),
    };
    out.push(b'\n');
    if counts.is_empty() {
        out.extend_from_slice(format!("    {}\n", say!("This commit changed no file.")).as_bytes());
    }
    for line in counts.split_inclusive(|&byte| byte == b'\n') {
        let mut fields = line.splitn(3, |&byte| byte == b'\t');
        if let (Some(added), Some(deleted), Some(path)) =
            (fields.next(), fields.next(), fields.next())
        {
            let count = |field: &[u8]| std::str::from_utf8(field).ok()?.parse().ok();
            let counts = counts_of(count(added), count(deleted));
            out.extend_from_slice(format!("    {counts:<10}  ").as_bytes());
            out.extend_from_slice(path);
        }
    }
    if !patch.is_empty() {
        out.push(b'\n');
        out.extend_from_slice(&readable(patch));
    }
    out
}

pub(crate) fn counts_of(added: Option<u64>, deleted: Option<u64>) -> String {
    match (added, deleted) {
        (Some(added), Some(deleted)) => format!("+{added} -{deleted}"),
        _ => say!("binary").to_owned(),
    }
}

#[cfg(test)]
mod tests;
