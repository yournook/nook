//! Sizes as a person writes and reads them: a whole number with `MB`, `GB`, or `TB`, such as
//! `5GB`. They are decimal, as the system and the makers of disks count: 1 GB is 1000 MB.

const MB: u64 = 1_000_000;
const GB: u64 = 1000 * MB;
const TB: u64 = 1000 * GB;

/// Reads a size such as `500MB`, `5GB`, or `1TB`. A `0` needs no unit.
///
/// # Errors
///
/// Returns what is wrong with `text`, for a person to read.
pub(crate) fn parse(text: &str) -> Result<u64, String> {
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
pub(crate) fn show(bytes: u64) -> String {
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
mod tests {
    use super::{parse, show, show_free};

    #[test]
    fn a_size_has_a_whole_number_and_a_unit_and_reads_back() {
        for (text, bytes, shown) in [
            ("0", 0, "0 MB"),
            ("0GB", 0, "0 MB"),
            ("1MB", 1_000_000, "1 MB"),
            ("999MB", 999_000_000, "999 MB"),
            ("1000MB", 1_000_000_000, "1 GB"),
            ("5GB", 5_000_000_000, "5 GB"),
            ("2TB", 2_000_000_000_000, "2000 GB"),
        ] {
            assert_eq!(parse(text), Ok(bytes), "{text}");
            assert_eq!(show(bytes), shown);
        }
    }

    #[test]
    fn a_size_that_is_not_clear_is_refused() {
        for text in [
            "", "5", "GB", "5 GB", "5gb", "5G", "5GiB", "1.5GB", "-5GB", "+5GB", "5GB ", "00",
        ] {
            assert_eq!(
                parse(text).unwrap_err(),
                format!(
                    "invalid size {text:?}: expected a whole number followed by MB, GB or TB, \
                     such as \"500MB\" or \"5GB\", or \"0\""
                )
            );
        }
        for text in ["99999999TB", "99999999999999999999MB"] {
            assert_eq!(
                parse(text).unwrap_err(),
                format!("invalid size {text:?}: it is larger than any disk")
            );
        }
    }

    #[test]
    fn a_little_is_not_nothing_and_what_is_free_never_looks_like_more() {
        for (bytes, shown, free) in [
            (0, "0 MB", "0 MB"),
            (1, "0.1 MB", "0 MB"),
            (100_000, "0.1 MB", "0.1 MB"),
            (5_200_000, "5.2 MB", "5.2 MB"),
            (134_000_001, "134.1 MB", "134 MB"),
            (3_140_000_000, "3.2 GB", "3.1 GB"),
            (4_999_999_999, "5 GB", "4.9 GB"),
        ] {
            assert_eq!(show(bytes), shown);
            assert_eq!(show_free(bytes), free);
        }
    }
}
