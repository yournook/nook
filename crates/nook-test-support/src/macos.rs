//! How the files begin that macOS writes by itself.

/// What the Finder writes as `.DS_Store`.
pub const DS_STORE: &str = "\0\0\0\u{1}Bud1\0\0";

/// What macOS writes as `._name` beside the file `name`.
pub const APPLE_DOUBLE: &str = "\0\u{5}\u{16}\u{7}\0\u{2}\0\0";
