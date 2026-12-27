//! Reads the code of Nook and refuses `Path::exists`, which says no also if nobody can tell.
//!
//! Clippy could refuse it by its type. But it would do so in the unit tests too, where it is right,
//! and they cannot allow it without allowing everything else in `clippy.toml`.

use std::fs;
use std::path::{Path, PathBuf};

use proc_macro2::{Delimiter, TokenStream, TokenTree};

/// These crates only help tests, or try what a system does.
const NOT_PART_OF_NOOK: [&str; 2] = ["nook-test-support", "nook-platform-experiments"];

/// What is in the code of one file, without what is only for tests.
#[derive(Debug, Default)]
struct Found {
    /// The modules that are in files of their own, as paths below the directory for them.
    modules: Vec<PathBuf>,
    /// The lines that ask with `Path::exists`.
    lines: Vec<usize>,
}

/// Whether the attribute with this content leaves out what follows, except in tests.
fn is_only_for_tests(attribute: &TokenStream) -> bool {
    let text: String = attribute.to_string().split_whitespace().collect();
    text == "cfg(test)" || text.starts_with("cfg(all(test,")
}

/// Adds what is in `code`, which is in the module `inside` of its file.
fn look(code: TokenStream, inside: &Path, found: &mut Found) {
    let trees: Vec<_> = code.into_iter().collect();
    let is = |index: usize, text: &str| match trees.get(index) {
        Some(TokenTree::Ident(ident)) => ident == text,
        Some(TokenTree::Punct(punct)) => text == punct.as_char().to_string(),
        _ => false,
    };
    let group = |index: usize, delimiter| match trees.get(index) {
        Some(TokenTree::Group(group)) if group.delimiter() == delimiter => Some(group.stream()),
        _ => None,
    };
    let mut is_skipped = false;
    let mut index = 0;
    while index < trees.len() {
        if is(index, "#")
            && let Some(attribute) = group(index + 1, Delimiter::Bracket)
        {
            is_skipped |= is_only_for_tests(&attribute);
            index += 2;
            continue;
        }
        if is_skipped {
            let is_end = is(index, ";") || is(index, ",");
            is_skipped = !is_end && group(index, Delimiter::Brace).is_none();
            index += 1;
            continue;
        }
        if is(index, "mod")
            && let Some(TokenTree::Ident(name)) = trees.get(index + 1)
        {
            let module = inside.join(name.to_string());
            if let Some(content) = group(index + 2, Delimiter::Brace) {
                look(content, &module, found);
            } else {
                found.modules.push(module);
            }
            index += 3;
            continue;
        }
        if is(index, "exists") && index > 0 {
            let is_call = is(index - 1, ".")
                && group(index + 1, Delimiter::Parenthesis).is_some_and(|given| given.is_empty());
            let is_named = is(index - 1, ":")
                && index > 2
                && (is(index - 3, "Path") || is(index - 3, "PathBuf"));
            if is_call || is_named {
                found.lines.push(trees[index].span().start().line);
            }
        }
        if let TokenTree::Group(group) = &trees[index] {
            look(group.stream(), inside, found);
        }
        index += 1;
    }
}

fn found_in(code: &str) -> Found {
    let mut found = Found::default();
    let code = code.parse().expect("the code should be Rust");
    look(code, Path::new(""), &mut found);
    found
}

/// Where the code of the program or library in `root` asks with `Path::exists`. Adds the files that
/// it is in to `files`.
fn uses_in(root: &Path, files: &mut Vec<PathBuf>) -> Vec<String> {
    let mut uses = Vec::new();
    let source = root.parent().expect("it is in a directory").to_owned();
    let mut next = vec![(root.to_owned(), source)];
    while let Some((file, modules)) = next.pop() {
        let code = fs::read_to_string(&file).expect("the file should be read");
        let found = found_in(&code);
        let lines = found.lines.iter();
        uses.extend(lines.map(|line| format!("{}:{line}", file.display())));
        for module in found.modules {
            let module = modules.join(module);
            let places = [module.with_added_extension("rs"), module.join("mod.rs")];
            let place = places.into_iter().find(|place| place.is_file());
            let place = place.unwrap_or_else(|| panic!("no file has {}", module.display()));
            next.push((place, module));
        }
        files.push(file);
    }
    uses
}

#[test]
fn nothing_that_nobody_can_look_up_is_taken_for_missing() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let (mut files, mut uses) = (Vec::new(), Vec::new());
    for entry in fs::read_dir(crates).expect("the crates should be listed") {
        let package = entry.expect("the entry should be read").path();
        let is_crate = package.join("Cargo.toml").is_file();
        if !is_crate || NOT_PART_OF_NOOK.iter().any(|name| package.ends_with(name)) {
            continue;
        }
        let before = files.len();
        for root in ["src/lib.rs", "src/main.rs"].map(|root| package.join(root)) {
            if root.is_file() {
                uses.extend(uses_in(&root, &mut files));
            }
        }
        assert_ne!(files.len(), before, "no code in {}", package.display());
    }
    // Otherwise a mistake in how this follows the modules could switch it off.
    for part in [
        "nook-core/src/scheduler/run_again.rs",
        "nook-cli/src/update.rs",
    ] {
        assert!(files.contains(&crates.join(part)), "{part} was not read");
    }
    assert!(
        uses.is_empty(),
        "`Path::exists` also says no if nobody can tell, for example because a directory cannot be \
         read. Ask with `is_gone` for a worktree, with `may_have_database` for a database, and else \
         with `is_there` or `Path::try_exists`, and decide what holds after an error:\n{}",
        uses.join("\n")
    );
}

#[test]
fn a_use_is_found_wherever_the_program_has_it() {
    for (code, line) in [
        // The one that dropped a task whose worktree was on a disk that was away.
        ("fn f() {\n    Ok(is_ours && task.worktree.exists())\n}", 2),
        ("fn f() { paths.find(|path| path.exists()) }", 1),
        ("fn f() { paths.any(Path::exists) }", 1),
        ("fn f() { paths.any(std::path::PathBuf::exists) }", 1),
        ("fn f() { assert!(\n !path\n .exists()); }", 3),
        ("#[cfg(test)]\nuse a::{b, c};\nfn f() { path.exists() }", 3),
        ("#[cfg(test)]\nmod tests;\nfn f() { path.exists() }", 3),
        (
            "struct A { #[cfg(test)] a: B,\n b: [u8; path.exists()] }",
            2,
        ),
        // A Mac does not compile it, but it is read there too.
        ("#[cfg(target_os = \"linux\")]\nfn f() { path.exists() }", 2),
        ("#[cfg(not(test))]\nfn f() { path.exists() }", 2),
        ("#[cfg(any(test, unix))]\nfn f() { path.exists() }", 2),
        ("mod a { fn f() { path.exists() } }", 1),
    ] {
        assert_eq!(found_in(code).lines, [line], "{code}");
    }
}

#[test]
fn what_is_for_tests_or_asks_something_else_is_accepted() {
    for code in [
        "fn f() { path.try_exists()? }",
        "fn f() { fs::exists(path)? }",
        "fn f() { store.exists(id) }",
        "fn f() { Task::exists }",
        "/// `path.exists()`\nfn f() { \"path.exists()\" }",
        "exists",
        "#[cfg(test)]\nfn f() { path.exists() }",
        "#[cfg(test)]\n#[allow(dead_code)]\nfn f() { path.exists() }",
        "#[cfg(all(test, unix))]\nmod tests { fn f() { path.exists() } }",
        "mod a { #[cfg(test)] mod tests { fn f() { path.exists() } } }",
    ] {
        assert_eq!(found_in(code).lines, [0; 0], "{code}");
    }
}

#[test]
fn the_files_of_modules_are_known_unless_they_are_for_tests() {
    let code = "pub mod a;\n#[cfg(unix)] mod b { pub(crate) mod c; }\n#[cfg(test)] mod tests;";
    let expected = ["a", "b/c"].map(PathBuf::from);
    assert_eq!(found_in(code).modules, expected);
}
