use std::path::Path;

use similar::TextDiff;

/// Asserts that `actual` is the content of the golden file at `path`.
///
/// With `UPDATE_GOLDEN=1` in the environment, writes `actual` to the file
/// instead, creating parent directories.
///
/// # Panics
///
/// Panics with a unified diff if the file differs or is missing, or if it
/// cannot be written.
#[track_caller]
pub fn assert_golden(path: impl AsRef<Path>, actual: &str) {
    let path = path.as_ref();
    if std::env::var_os("UPDATE_GOLDEN").is_some_and(|value| value == "1") {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("golden directory should be created");
        }
        std::fs::write(path, actual).expect("golden file should be written");
        return;
    }
    let (expected, missing) = match std::fs::read_to_string(path) {
        Ok(expected) => (expected, ""),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            (String::new(), " (the file does not exist)")
        }
        Err(error) => panic!("golden file {} cannot be read: {error}", path.display()),
    };
    if expected != actual {
        let diff = TextDiff::from_lines(expected.as_str(), actual)
            .unified_diff()
            .header("expected", "actual")
            .to_string();
        panic!(
            "golden file {}{missing} differs\n{diff}\nrerun with UPDATE_GOLDEN=1 to update it",
            path.display()
        );
    }
}
