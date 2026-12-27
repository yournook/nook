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

fn is(tree: Option<&TokenTree>, text: &str) -> bool {
    match tree {
        Some(TokenTree::Ident(ident)) => ident == text,
        Some(TokenTree::Punct(punct)) => text == punct.as_char().to_string(),
        _ => false,
    }
}

/// The place after the item, the statement, the field, or the arm of a `match` that begins at
/// `start`.
fn end_of(trees: &[TokenTree], start: usize) -> usize {
    let is = |index: usize, texts: &[&str]| texts.iter().any(|text| is(trees.get(index), text));
    let is_group = |index: usize, delimiter| match trees.get(index) {
        Some(TokenTree::Group(group)) => group.delimiter() == delimiter,
        _ => false,
    };
    let is_block = |index: usize| is_group(index, Delimiter::Brace);
    // Such as `pub(crate) unsafe extern "C" fn`.
    let is_word = |index: &usize| {
        let tree = trees.get(*index);
        matches!(tree, Some(TokenTree::Ident(_) | TokenTree::Literal(_)))
            || is_group(*index, Delimiter::Parenthesis)
    };
    let mut words = (start..trees.len()).take_while(is_word);
    let has_body = words.any(|word| {
        is(word, &["fn", "struct", "enum", "impl", "trait", "mod"])
            || is(word, &["extern", "macro_rules"])
    });
    let mut first = start + usize::from(is(start, &["pub"]));
    first += usize::from(first > start && is_group(first, Delimiter::Parenthesis));
    let has_value = !has_body && is(first, &["use", "static", "const", "type", "let"]);
    let blocks = ["if", "for", "while", "loop", "match", "unsafe"];
    let is_blocks = is_block(start) || is(start, &blocks);

    // How many `<` are open, whose commas are between the arguments of a type.
    let mut open = 0_usize;
    let mut was_opened = false;
    for index in start..trees.len() {
        if is(index, &[";"]) {
            return index + 1;
        }
        if has_value {
            continue;
        }
        if has_body {
            // Not one between the arguments of a type, as in `A<{ 1 }>`.
            if is_block(index) && !is(index + 1, &[">", ","]) {
                return index + 1;
            }
            continue;
        }
        let touches = index > start && trees[index - 1].span().end() == trees[index].span().start();
        if is(index, &["<"]) {
            // The format has spaces around one that compares, as in `a < b`.
            was_opened = if index > start && is(index - 1, &["<"]) {
                was_opened
            } else {
                touches || index == start || matches!(trees[index - 1], TokenTree::Punct(_))
            };
            open += usize::from(was_opened);
        } else if is(index, &[">"]) {
            let is_arrow = touches && is(index - 1, &["-", "="]);
            open = open.saturating_sub(usize::from(!is_arrow));
        } else if is(index, &[","]) && open == 0 {
            return index + 1;
        } else if is_block(index) && !is(index + 1, &["else", ","]) {
            // After `=>` or the `!` of a macro.
            if is_blocks || (index > start && is(index - 1, &[">", "!"])) {
                return index + 1;
            }
        }
    }
    trees.len()
}

/// Adds what is in `code`, which is in the module `inside` of its file.
fn look(code: TokenStream, inside: &Path, found: &mut Found) {
    let trees: Vec<_> = code.into_iter().collect();
    let is = |index: usize, text: &str| is(trees.get(index), text);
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
            is_skipped = false;
            index = end_of(&trees, index);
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
         read or a disk is away. Use instead:\n\
         - `worktree::is_gone` for what can be work or lead to it, above all a worktree. A link that \
         leads nowhere is an error, because its disk can be away.\n\
         - `NookDir::has_database`, or just `Stores::open`, for the database of a project.\n\
         - `paths::is_there` for everything else in nook-core, such as a file of Nook or of Git. A \
         link that leads nowhere counts as missing.\n\
         - `Path::try_exists` in the other crates.\n\
         Do not take the error for a no: pass it on, or do nothing and say why. Found in:\n{}",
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
        (
            "struct A { #[cfg(test)] a: HashMap<K, Vec<V>>,\n b: [u8; path.exists()] }",
            2,
        ),
        (
            "#[cfg(test)]\nfn a() -> Result<A, B> {}\nfn f() { path.exists() }",
            3,
        ),
        (
            "#[cfg(test)]\nfn a() -> A<{ B }> {}\nfn f() { path.exists() }",
            3,
        ),
        (
            "#[cfg(test)]\nstruct A(B<C, D>);\nfn f() { path.exists() }",
            3,
        ),
        (
            "#[cfg(test)]\npub(crate) const A: B<C, D> = B { c };\nfn f() { path.exists() }",
            3,
        ),
        (
            "match a { #[cfg(test)] A { b, .. } if b < 1 => c(),\n _ => path.exists() }",
            2,
        ),
        (
            "match a { #[cfg(test)] A if b << 1 > 2 => { c() }\n _ => path.exists() }",
            2,
        ),
        (
            "match a { #[cfg(test)] A => b::<C, D>(),\n _ => path.exists() }",
            2,
        ),
        ("fn f() { #[cfg(test)] a(b, c);\n path.exists() }", 2),
        ("fn f() { #[cfg(test)] a! { b }\n path.exists() }", 2),
        ("fn f() { #[cfg(test)] { a() }\n path.exists() }", 2),
        (
            "fn f() { #[cfg(test)] for a in [b, c] {}\n path.exists() }",
            2,
        ),
        (
            "fn f() { #[cfg(test)] if let A = b {} else {}\n path.exists() }",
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
        "#[cfg(test)]\nfn f() -> Result<bool, Error> { path.exists() }",
        "#[cfg(test)]\npub(crate) async fn f<A, B>(a: A) { path.exists() }",
        "#[cfg(test)]\nfn f<A>() where A: B<C, D>, C: E { path.exists() }",
        "#[cfg(test)]\nfn f() -> A<{ B }, C> { path.exists() }",
        "#[cfg(test)]\nimpl<A, B> C<A, B> for D { fn f() { path.exists() } }",
        "#[cfg(test)]\nconst A: B<C, D> = { path.exists() };",
        "struct A { #[cfg(test)] a: <B as C<D, E>>::F<[u8; path.exists()]>, b: G }",
        "struct A { #[cfg(test)] a: fn(B) -> C<D, [u8; path.exists()]>, b: G }",
        "match a { #[cfg(test)] A if b < c => path.exists(), _ => d }",
        "fn f() { #[cfg(test)] if a { b } else { path.exists() } }",
        "fn f() { #[cfg(test)] let a = A { b }.c(path.exists()); }",
        "fn f() { #[cfg(test)] let a = b! { c }.d(path.exists()); }",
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
