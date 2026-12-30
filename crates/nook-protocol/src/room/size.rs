//! Sizes as a person writes and reads them: a whole number with `MB`, `GB`, or `TB`, such as
//! `5GB`. They are decimal, as the system and the makers of disks count: 1 GB is 1000 MB.

const MB: u64 = 1_000_000;
const GB: u64 = 1000 * MB;
pub const TB: u64 = 1000 * GB;

/// Reads a size such as `500MB`, `5GB`, or `1TB`. A `0` needs no unit.
///
/// # Errors
///
/// Returns what is wrong with `text`, for a person to read.
pub fn parse(text: &str) -> Result<u64, String> {
    if text == "0" {
        return Ok(0);
    }
    let invalid = || {
        format!(
            "invalid size {text:?}: expected a whole number followed by MB, GB or TB, such as \
             \"500MB\" or \"5GB\", or \"0\""
        )
    };
    let units = [("MB", MB), ("GB", GB), ("TB", TB)];
    let (digits, unit) = { units.into_iter() }
        .find_map(|(name, unit)| Some((text.strip_suffix(name)?, unit)))
        .ok_or_else(invalid)?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid());
    }
    let count: Option<u64> = digits.parse().ok();
    count
        .and_then(|count| count.checked_mul(unit))
        .ok_or_else(|| format!("invalid size {text:?}: it is larger than any disk"))
}

/// `bytes` for a person, such as `5.2 MB` or `5 GB`. It is rounded up, so that a little is not
/// nothing.
#[must_use]
pub fn show(bytes: u64) -> String {
    let (unit, name) = unit_of(bytes);
    let tenths = bytes.div_ceil(unit / 10);
    match tenths % 10 {
        0 => format!("{} {name}", tenths / 10),
        tenth => format!("{}.{tenth} {name}", tenths / 10),
    }
}

/// Like [`show`], but rounded down. What is free must not look like more than it is, or it could
/// look like enough.
pub(crate) fn show_free(bytes: u64) -> String {
    let (unit, _) = unit_of(bytes);
    show(bytes - bytes % (unit / 10))
}

fn unit_of(bytes: u64) -> (u64, &'static str) {
    if bytes < GB { (MB, "MB") } else { (GB, "GB") }
}

#[cfg(test)]
mod tests;
