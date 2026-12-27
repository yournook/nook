//! Turning the output of Git into a patch for a person.

use nook_core::commits::{FILE_HEADER, TaskCommit, name_in_header};

/// What the line that names a file begins with. No line of a hunk does, because
/// each has a sign or a space first.
pub(crate) const FILE: &str = "file ";

/// The lines of a file header that say nothing to a person, or that the line with
/// the name already says.
const NOISE: [&[u8]; 3] = [b"index ", b"--- ", b"+++ "];

/// `patch` with one line for the header of each file, and with the lines that say
/// that it is new, deleted, or binary.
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

/// What a person sees of a commit: its message, its files with their counts, and
/// the patch. `patch` is the output of
/// [`commit_patch`](nook_core::commits::commit_patch).
pub(crate) fn commit(commit: &TaskCommit, patch: &[u8]) -> Vec<u8> {
    // The spaces keep a list in the message from looking like a patch.
    let mut out = format!("    commit {}\n\n", commit.hash).into_bytes();
    for line in commit.message.lines() {
        out.extend_from_slice(format!("    {line}\n").as_bytes());
    }
    let (counts, patch) = match patch.windows(2).position(|pair| pair == b"\n\n") {
        Some(at) if !patch.starts_with(FILE_HEADER) => (&patch[..=at], &patch[at + 2..]),
        _ => (patch, &b""[..]),
    };
    out.push(b'\n');
    if counts.is_empty() {
        out.extend_from_slice(b"    This commit changed no file.\n");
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

/// `+12 -3`, or `binary` for a file without lines.
pub(crate) fn counts_of(added: Option<u64>, deleted: Option<u64>) -> String {
    match (added, deleted) {
        (Some(added), Some(deleted)) => format!("+{added} -{deleted}"),
        _ => "binary".to_owned(),
    }
}

#[cfg(test)]
mod tests;
