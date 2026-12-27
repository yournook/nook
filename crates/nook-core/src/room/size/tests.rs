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
