//! Finds the tests in source files, and what keeps them from running. Nothing is run, and nothing
//! here knows Nook or Git.
//!
//! Another language is a file such as `go.rs` and one line in [`LANGUAGES`]. The core also weakens
//! the tests of a project in it on purpose, see `run/judgment/weakening.rs` there.
//!
//! Rust is not here. Its tests are found in tokens, because the arguments of a macro have no syntax
//! tree.

mod go;
mod javascript;
mod python;
mod ruby;
mod walk;

pub use walk::{Language, Place, Role, Scope};

/// Apart from Rust.
const LANGUAGES: &[&Language] = &[
    &go::GO,
    &javascript::JAVASCRIPT,
    &javascript::TYPESCRIPT,
    &javascript::TSX,
    &python::PYTHON,
    &ruby::RUBY,
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tests {
    pub all: Vec<Test>,
    /// In the order of the file.
    pub focused: Vec<Focus>,
}

impl From<Vec<Test>> for Tests {
    /// For a language that cannot focus a test.
    fn from(all: Vec<Test>) -> Self {
        let focused = Vec::new();
        Self { all, focused }
    }
}

/// The tests that are not focused do not run. A group can be focused although no test is seen in
/// it, because a function that it calls can have them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Focus {
    pub name: String,
    pub line: u32,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Test {
    pub name: String,
    pub line: u32,
    /// Whether it never runs, such as with `#[ignore]` in Rust. A skip under a condition is one of
    /// the `conditions` instead.
    pub is_ignored: bool,
    /// What has to hold for all of it to run, in a form that does not depend on the format.
    pub conditions: Vec<String>,
    /// Those of its file and its class. What they do is in `is_ignored` and in `conditions` too.
    /// Only Python and Ruby have them.
    pub markers: Vec<Marker>,
    /// Only Rust has this.
    pub should_panic: bool,
    pub assertions: usize,
    /// After the name, without comments and line breaks.
    pub code: String,
    /// Each runs as a test of its own, such as those of `#[case]` in Rust. The name of a case can
    /// be empty, and its code is what the test gets. What holds for all of them is only in the test
    /// itself.
    pub cases: Vec<Test>,
}

impl Test {
    #[must_use]
    pub fn short_name(&self) -> &str {
        self.name.rsplit("::").next().unwrap_or(&self.name)
    }
}

/// What skips every test of a file or a class, such as `pytestmark` in Python.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    pub line: u32,
    /// Those of [`Test::conditions`] that come from it. Empty if the tests never run.
    pub conditions: Vec<String>,
}

/// The tests of a version are `Err` with the reason if they could not be read, and empty if the
/// file did not exist in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestFile {
    pub path: String,
    pub before: Result<Tests, String>,
    pub after: Result<Tests, String>,
}

/// The file `path` is relative to the repository root. `None` if no language here says that it
/// holds tests.
#[must_use]
pub fn language_of(path: &str) -> Option<&'static Language> {
    let mut languages = LANGUAGES.iter().copied();
    languages.find(|language| (language.is_test_file)(path))
}
