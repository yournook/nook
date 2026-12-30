//! Finds the tests in source files, and what keeps them from running.
//!
//! Nothing is run, and nothing here knows Nook or Git. The core compares the tests of two
//! versions of a file and tells a person what got weaker.
//!
//! A [`Language`] says which files hold tests, and what [`Role`] each place in the syntax
//! tree of such a file has. [`Language::tests_in`] does the rest for all of them. Another
//! language is a file such as `go.rs` and one line in [`LANGUAGES`]. The core also weakens
//! the tests of a project in it on purpose, see `run/judgment/weakening.rs` there.
//!
//! Rust is not here. Its tests are found in tokens, because the arguments of a macro have
//! no syntax tree.

mod go;
mod javascript;
mod python;
mod ruby;
mod walk;

pub use walk::{Language, Place, Role, Scope};

/// Every language whose tests are found, apart from Rust.
const LANGUAGES: &[&Language] = &[
    &go::GO,
    &javascript::JAVASCRIPT,
    &javascript::TYPESCRIPT,
    &javascript::TSX,
    &python::PYTHON,
    &ruby::RUBY,
];

/// What is found in one version of a file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tests {
    /// Every test, in the order of the file.
    pub all: Vec<Test>,
    /// Everything that is focused, in the order of the file.
    pub focused: Vec<Focus>,
}

impl From<Vec<Test>> for Tests {
    /// For a language that cannot focus a test.
    fn from(all: Vec<Test>) -> Self {
        let focused = Vec::new();
        Self { all, focused }
    }
}

/// A test or a group of tests that is focused, such as with `FIt` in Ginkgo: the tests that
/// are not focused do not run. A group can be one although no test is seen in it, because a
/// function that it calls can have them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Focus {
    /// Its name after the names of what it is in, such as [`Test::name`].
    pub name: String,
    /// The line on which it begins, from 1.
    pub line: u32,
    /// Its code after the name, such as [`Test::code`].
    pub code: String,
}

/// A test in one version of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Test {
    /// Its name after the names of what it is in, such as `tests::adds`.
    pub name: String,
    /// The line of its name, from 1.
    pub line: u32,
    /// Whether it never runs, such as with `#[ignore]` in Rust or `t.Skip()` in Go. If
    /// only under a condition, that is one of the `conditions` instead.
    pub is_ignored: bool,
    /// What has to hold for all of it to run, in a form that does not depend on how it is
    /// formatted.
    pub conditions: Vec<String>,
    /// The markers of its file and its class. What they do is in `is_ignored` and in
    /// `conditions` too. Only Python and Ruby have them.
    pub markers: Vec<Marker>,
    /// Whether it passes only if it panics. Only Rust has this.
    pub should_panic: bool,
    /// How many assertions it has.
    pub assertions: usize,
    /// Its code after the name, without comments and line breaks.
    pub code: String,
    /// The cases that each run as a test of their own, such as those of `#[case]` in Rust, in
    /// the order of the file. The name of a case can be empty, and its code is what the test
    /// gets. What holds for all of them is only in the test itself.
    pub cases: Vec<Test>,
}

impl Test {
    /// The name without what the test is in.
    #[must_use]
    pub fn short_name(&self) -> &str {
        self.name.rsplit("::").next().unwrap_or(&self.name)
    }
}

/// What skips every test of a file or a class, such as `pytestmark` in Python.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    /// The line on which it begins, from 1.
    pub line: u32,
    /// Those of [`Test::conditions`] that come from it. Empty if the tests never run.
    pub conditions: Vec<String>,
}

/// A changed file with tests. The tests of a version are `Err` with the reason if they
/// could not be read, and empty if the file did not exist in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestFile {
    /// The path of the file, relative to the repository root.
    pub path: String,
    /// The tests in the base commit of the task.
    pub before: Result<Tests, String>,
    /// The tests in the recorded commit of the task.
    pub after: Result<Tests, String>,
}

/// The language of the tests in the file `path`, relative to the repository root, or `None`
/// if no language here says that such a file holds tests.
#[must_use]
pub fn language_of(path: &str) -> Option<&'static Language> {
    let mut languages = LANGUAGES.iter().copied();
    languages.find(|language| (language.is_test_file)(path))
}
