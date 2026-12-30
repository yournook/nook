//! Reads the code of nook-core and refuses a use of a higher layer.
//!
//! The layers and what is in them are in `CONTRIBUTING.md`, under "The layers of nook-core". Without
//! this order, nearly every module depended on every other one, and nobody could tell what a change
//! can break (#479).
//!
//! Unit tests may use higher layers. Some of them build what they need with the scheduler or an
//! agent. Documentation may name everything too.

use std::fs;
use std::path::Path;

use crate::source::{Found, files_of, found_in};

/// From the bottom up.
const LAYERS: [&str; 5] = ["system", "repository", "records", "run", "service"];

/// The uses of a higher layer in the file `path` below `src`, with what was `found` in it.
fn uses_up(path: &str, found: &Found) -> Vec<String> {
    let modules: Vec<_> = path.trim_end_matches(".rs").split('/').collect();
    let place = |name: &str| LAYERS.iter().position(|layer| *layer == name);
    let Some(own) = place(modules[0]) else {
        return Vec::new();
    };
    let is_from_root = |up: Option<usize>| up.is_none_or(|up| up == modules.len());
    let uses = found.uses.iter().filter(|it| is_from_root(it.up));
    let higher = uses.filter(|it| place(&it.name).is_some_and(|used| used > own));
    let named = |line, name: &str| format!("{path}:{line}: `{}` uses `{name}`", modules[0]);
    higher.map(|it| named(it.line, &it.name)).collect()
}

#[test]
fn no_layer_uses_a_higher_one() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let files = files_of(&source.join("lib.rs"));
    let mut uses = Vec::new();
    for (file, found) in &files {
        let path = file.strip_prefix(&source).expect("it is in there");
        uses.extend(uses_up(path.to_str().expect("it is UTF-8"), found));
    }
    assert!(
        uses.is_empty(),
        "A layer of nook-core uses only itself and those below it. From the bottom up, they are {}. \
         Do one of these, the first that fits:\n\
         - Take a type from `nook_protocol` if it comes from there.\n\
         - Move what is used down, if it needs nothing of its layer, or pass it as an argument.\n\
         - Move what uses it up.\n\
         `CONTRIBUTING.md` says what is in each layer. Found in crates/nook-core/src:\n{}",
        LAYERS.join(", "),
        uses.join("\n")
    );
}

/// Otherwise the test above would not look at a module beside them.
#[test]
fn every_module_is_in_a_layer() {
    let lib = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs");
    let code = fs::read_to_string(lib).expect("the file should be read");
    let mut modules = found_in(&code).modules;
    modules.sort_unstable();
    let mut layers = LAYERS.map(Path::new);
    layers.sort_unstable();
    assert_eq!(
        modules, layers,
        "put a new module into the directory of its layer, see `CONTRIBUTING.md`"
    );
}

#[test]
fn a_use_of_a_higher_layer_is_found_wherever_it_is() {
    for (path, code, expected) in [
        (
            "system/paths.rs",
            "\nuse crate::run::worktree::is_gone;",
            "2: `system` uses `run`",
        ),
        (
            "system.rs",
            "use crate::run::worktree;",
            "1: `system` uses `run`",
        ),
        (
            "records/task/history.rs",
            "fn f() { crate::service::daemon::run() }",
            "1: `records` uses `service`",
        ),
        (
            "run/check.rs",
            "use crate::{\n    Error, records::{store, task},\n    service::peer,\n};",
            "3: `run` uses `service`",
        ),
        (
            "repository/git.rs",
            "macro_rules! a { () => { $crate::records::b!() } }",
            "1: `repository` uses `records`",
        ),
        (
            "repository/git.rs",
            "use super::super::records::store;",
            "1: `repository` uses `records`",
        ),
        (
            "repository/git/merge.rs",
            "mod a { use super::super::super::super::run::b; }",
            "1: `repository` uses `run`",
        ),
        (
            "repository/git.rs",
            "#[cfg(test)]\nuse a::b;\nuse crate::run::c;",
            "3: `repository` uses `run`",
        ),
    ] {
        let expected = format!("{path}:{expected}");
        assert_eq!(uses_up(path, &found_in(code)), [expected], "{code}");
    }
}

#[test]
fn what_is_not_above_a_layer_or_only_for_tests_is_accepted() {
    for (path, code) in [
        (
            "run/check.rs",
            "use crate::{Error, records::store, run::step, system::paths};",
        ),
        ("lib.rs", "pub use crate::service::daemon;"),
        (
            "system/room.rs",
            "/// See [`crate::run::check`].\n// crate::run::check\nfn f() {}",
        ),
        (
            "system/room.rs",
            "#[cfg(test)]\nuse crate::run::check;\n#[cfg(test)]\nmod tests { use crate::run::a; }",
        ),
        // Another `run`, which is no layer.
        (
            "repository/git.rs",
            "use super::run;\nuse self::run::a;\nfn f() { a::run::b(); }",
        ),
        ("repository/git.rs", "mod a { use super::run; }"),
    ] {
        assert!(uses_up(path, &found_in(code)).is_empty(), "{code}");
    }
}
