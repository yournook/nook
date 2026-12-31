//! Reads the comments and the strings of all crates and refuses the name of a decision that leads
//! nowhere. A test names the rule that it protects, such as `docs/task-model.md#change-the-table`.
//! `CONTRIBUTING.md` says when.
//!
//! Nothing here asks the network, so nobody checks the number of an issue, such as `#123`.
//!
//! It refuses a link in a document that leads to no file or to no heading in the same way.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

/// This file, whose examples lead nowhere on purpose.
const EXAMPLES: &str = "crates/nook-core/tests/decisions.rs";

/// The anchors of each document, by its path from the root of the repository.
type Documents = BTreeMap<String, Vec<String>>;

/// The anchors of the headings in `document`, as GitHub makes them.
fn anchors(document: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    // The mark of the code block that is open, and how many of it opened the block.
    let mut open: Option<(char, usize)> = None;
    for line in document.lines() {
        let text = line.trim();
        let fence = ['`', '~'].into_iter().find_map(|mark| {
            let count = text.chars().take_while(|char| *char == mark).count();
            (count >= 3).then_some((mark, count))
        });
        if let Some((mark, count)) = open {
            let is_end = fence.is_some_and(|(other, others)| other == mark && others >= count);
            if is_end && text.chars().all(|char| char == mark) {
                open = None;
            }
            continue;
        }
        open = fence;
        let title = text.trim_start_matches('#');
        let level = text.len() - title.len();
        let is_code = line.starts_with("    ") || line.starts_with('\t');
        if is_code || level > 6 || !title.starts_with(' ') {
            continue;
        }

        // Of a link, only the text is shown.
        let (mut shown, mut rest) = (String::new(), title.trim());
        while let Some((before, link)) = rest.split_once("](") {
            shown.push_str(before);
            rest = link.split_once(')').map_or("", |(_, after)| after);
        }
        shown.push_str(rest);
        let kept = |char: &char| char.is_alphanumeric() || "-_ ".contains(*char);
        let anchor: String = shown.to_lowercase().chars().filter(kept).collect();
        let anchor = anchor.replace(' ', "-");
        let before = seen.entry(anchor.clone()).or_default();
        found.push(match *before {
            0 => anchor,
            count => format!("{anchor}-{count}"),
        });
        *before += 1;
    }
    found
}

fn is_markdown(path: &str) -> bool {
    Path::new(path).extension().is_some_and(|it| it == "md")
}

/// A document that a text names.
#[derive(Debug)]
struct Name<'a> {
    line: usize,
    document: &'a str,
    heading: Option<&'a str>,
    is_in_comment: bool,
}

/// What begins a comment in the file at `path`. A Markdown file is read like one comment.
fn comment_mark(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("rs" | "js" | "mjs" | "ts" | "tsx" | "go") => "//",
        Some("sql") => "--",
        Some("md") => "",
        _ => "#",
    }
}

/// The documents that the file at `path` names. Outside of comments and strings, no code has
/// anything that looks like one, so this does not tell them from the rest.
fn names<'a>(path: &str, text: &'a str) -> Vec<Name<'a>> {
    let mut found = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let mark = comment_mark(path);
        let mut from = 0;
        while let Some(start) = line[from..].find("docs/").map(|at| from + at) {
            let is_in_path = |char: char| char.is_ascii_alphanumeric() || "-_./".contains(char);
            let rest = &line[start..];
            let end = rest.find(|char| !is_in_path(char)).unwrap_or(rest.len());
            from = start + end;
            // Not the full stop of a sentence.
            let document = rest[..end].trim_end_matches('.');
            let heading = rest[document.len()..].strip_prefix('#').map(|after| {
                let is_in_anchor = |char: char| char.is_alphanumeric() || "-_".contains(char);
                &after[..after.find(|c| !is_in_anchor(c)).unwrap_or(after.len())]
            });
            // One with a heading is a name also if somebody forgot the `.md`.
            if heading.is_some() || is_markdown(document) {
                found.push(Name {
                    line: index + 1,
                    document,
                    heading,
                    // An address such as `https://a.b` in a string begins no comment.
                    is_in_comment: line[..start].replace("://", "").contains(mark),
                });
            }
        }
    }
    found
}

/// The names in the file at `path` that lead nowhere, each with its line.
fn wrong_names(path: &str, text: &str, documents: &Documents) -> Vec<String> {
    let mut wrong = Vec::new();
    for name in names(path, text) {
        let Name { line, document, .. } = name;
        match (documents.get(document), name.heading) {
            // The path of a file in the repository of a test, such as `docs/a.md`.
            (None, None) if !name.is_in_comment => {}
            (None, _) => wrong.push(format!("{path}:{line}: there is no {document}")),
            (Some(anchors), Some(heading)) if !anchors.iter().any(|it| it == heading) => {
                wrong.push(format!("{path}:{line}: {document} has no #{heading}"));
            }
            (Some(_), _) => {}
        }
    }
    wrong
}

/// Adds the files below `directory`, without the golden files, which have no comments.
fn files(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).expect("the directory should be read") {
        let path = entry.expect("the entry should be read").path();
        if !path.is_dir() {
            found.push(path);
        } else if !path.ends_with("golden") {
            files(&path, found);
        }
    }
}

/// The files below `directory` of the repository, each with its path from the root and its text.
fn texts(directory: &str) -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut paths = Vec::new();
    files(&root.join(directory), &mut paths);
    let read = |path: PathBuf| {
        let name = path.strip_prefix(&root).expect("it is in the repository");
        let name = name.to_str().expect("its path is UTF-8").to_owned();
        let bytes = fs::read(&path).expect("the file should be read");
        (name, String::from_utf8_lossy(&bytes).into_owned())
    };
    paths.into_iter().map(read).collect()
}

#[test]
fn every_decision_that_a_text_names_is_there() {
    let pages = texts("docs").into_iter();
    let pages = pages.filter(|(path, _)| is_markdown(path));
    let documents: Documents = pages.map(|(path, text)| (path, anchors(&text))).collect();

    let (mut with_heading, mut wrong) = (Vec::new(), Vec::new());
    for (path, text) in texts("crates") {
        if path == EXAMPLES {
            continue;
        }
        let names = names(&path, &text).into_iter();
        let headings = names.filter_map(|name| Some((name.document.to_owned(), name.heading?)));
        with_heading.extend(headings.map(|(document, it)| format!("{path}: {document}#{it}")));
        wrong.extend(wrong_names(&path, &text, &documents));
    }
    // Otherwise a mistake in how this reads the files could switch it off.
    let one = "crates/nook-protocol/src/transition/tests.rs: docs/task-model.md#change-the-table";
    let is_read = with_heading.iter().any(|name| name == one);
    assert!(is_read, "not found, although it was there: {one}");
    assert!(
        wrong.is_empty(),
        "these names of decisions lead nowhere. If the heading has other words now, write those. \
         If the rule is in another place, name that one. If the rule is gone, find out what was \
         decided before you change the test. In a comment, a path such as docs/a.md is always one \
         of this repository, so describe a file that only a test has in other words:\n{}",
        wrong.join("\n")
    );
}

/// The links in the document at `path` that lead to no file below `root` or to no heading, each with
/// its line.
fn wrong_links(root: &Path, path: &str, text: &str) -> Vec<String> {
    let folder = root.join(path);
    let folder = folder.parent().expect("a file is in a directory");
    let (mut wrong, mut is_code) = (Vec::new(), false);
    for (index, line) in text.lines().enumerate() {
        is_code ^= line.trim_start().starts_with("```");
        if is_code {
            continue;
        }
        for link in line
            .split("](")
            .skip(1)
            .filter_map(|it| it.split(')').next())
        {
            let (file, heading) = link.split_once('#').unwrap_or((link, ""));
            let place = match file {
                "" => root.join(path),
                _ => folder.join(file),
            };
            let is_there = link.contains("://")
                || match fs::read_to_string(&place) {
                    Ok(page) => heading.is_empty() || anchors(&page).iter().any(|it| it == heading),
                    Err(_) => place.is_dir(),
                };
            if !is_there {
                wrong.push(format!("{path}:{}: {link}", index + 1));
            }
        }
    }
    wrong
}

#[test]
fn every_link_in_a_document_leads_somewhere() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut pages = texts("docs");
    pages.retain(|(path, _)| is_markdown(path));
    for page in ["README.md", "CONTRIBUTING.md", "SECURITY.md"] {
        let text = fs::read_to_string(root.join(page)).unwrap();
        pages.push((page.to_owned(), text));
    }

    let wrong = |(path, text): &(String, String)| wrong_links(&root, path, text);
    let wrong: Vec<String> = pages.iter().flat_map(wrong).collect();

    assert!(
        wrong.is_empty(),
        "these links lead nowhere:\n{}",
        wrong.join("\n")
    );
    let text = "[a](install.md) [b](gone.md)\n[c](#gone) [d](../README.md#gone) [e](https://a.b)\n\
                ```\n[f](gone.md)\n```\n";
    let expected = [
        "docs/x.md:1: gone.md",
        "docs/x.md:2: #gone",
        "docs/x.md:2: ../README.md#gone",
    ];
    assert_eq!(wrong_links(&root, "docs/x.md", text), expected);
}

const PAGE: &str = "# The rules\n\n## Change the table\n\nBoth of them.\n";

fn wrong_in(path: &str, text: &str, page: &str) -> Vec<String> {
    let documents = Documents::from([("docs/rules.md".to_owned(), anchors(page))]);
    wrong_names(path, text, &documents)
}

#[test]
fn a_name_that_leads_nowhere_is_found_with_its_file_and_line() {
    for (path, text, expected) in [
        // A document that does not exist.
        (
            "a.rs",
            "\n/// See `docs/gone.md`.",
            "2: there is no docs/gone.md",
        ),
        (
            "a.rs",
            "f(); // It is in docs/gone.md.",
            "1: there is no docs/gone.md",
        ),
        (
            "a.rs",
            "f(\"docs/gone.md#the-rules\")",
            "1: there is no docs/gone.md",
        ),
        (
            "a.rs",
            "// docs/rules#the-rules",
            "1: there is no docs/rules",
        ),
        ("a.rs", "// docs/Rules.md", "1: there is no docs/Rules.md"),
        ("a.rs", "// docs/b/a_b.md", "1: there is no docs/b/a_b.md"),
        ("a.mjs", "// docs/gone.md", "1: there is no docs/gone.md"),
        ("a.js", "// docs/gone.md", "1: there is no docs/gone.md"),
        ("a.ts", "// docs/gone.md", "1: there is no docs/gone.md"),
        ("a.tsx", "// docs/gone.md", "1: there is no docs/gone.md"),
        ("a.go", "// docs/gone.md", "1: there is no docs/gone.md"),
        ("a.pl", "# docs/gone.md", "1: there is no docs/gone.md"),
        ("a.sql", "-- docs/gone.md", "1: there is no docs/gone.md"),
        ("a.md", "docs/gone.md", "1: there is no docs/gone.md"),
        // A heading that does not exist.
        (
            "a.rs",
            "// docs/rules.md#gone",
            "1: docs/rules.md has no #gone",
        ),
        (
            "a.rs",
            "f(\"{a}\\ndocs/rules.md#gone says\")",
            "1: docs/rules.md has no #gone",
        ),
        (
            "a.rs",
            "// docs/rules.md#The-rules",
            "1: docs/rules.md has no #The-rules",
        ),
        ("a.rs", "// docs/rules.md#", "1: docs/rules.md has no #"),
        (
            "a.rs",
            "// docs/rules.md#über-uns",
            "1: docs/rules.md has no #über-uns",
        ),
        (
            "a.rs",
            "// docs/rules.md#the-rules, docs/rules.md#a_b.",
            "1: docs/rules.md has no #a_b",
        ),
    ] {
        assert_eq!(wrong_in(path, text, PAGE), [format!("{path}:{expected}")]);
    }
}

#[test]
fn what_is_there_and_the_files_of_a_test_are_accepted() {
    for text in [
        "/// `docs/rules.md` and docs/rules.md#the-rules.",
        "include_str!(\"../../../docs/rules.md\")",
        "f(\"see docs/rules.md#change-the-table\")",
        // Files in the repository of a test, and what is no name.
        "repo.write(\"docs/a.md\", \"a\"); // It is new.",
        "f(\"https://github.com/yournook/app/blob/main/docs/a.md\")",
        "// Everything in `docs/`, such as docs/images and `docs/*.md`.",
    ] {
        assert_eq!(wrong_in("a.rs", text, PAGE), [""; 0], "{text}");
    }
}

#[test]
fn the_anchors_are_those_that_github_makes() {
    for (page, expected) in [
        (
            "# One\n###### Six\n####### Seven\n#None\n#",
            &["one", "six"][..],
        ),
        (
            "## 1.9 The sandbox (#87, #88)?\n## What nook's `a_b` does - now",
            &["19-the-sandbox-87-88", "what-nooks-a_b-does---now"],
        ),
        (
            "## Resuming\n## Other\n## Resuming\n## resuming",
            &["resuming", "other", "resuming-1", "resuming-2"],
        ),
        (
            "## [The board](a.md#b) and [more](c.md)",
            &["the-board-and-more"],
        ),
        ("## A link](without an end", &["a-link"]),
        ("## Über uns", &["über-uns"]),
        // Code blocks, also in a list, and one that has the mark of another one in it.
        ("```sh\n# a\n```\n## b", &["b"]),
        ("1. c\n\n   ```sh\n   # a\n   ```\n   ## b", &["b"]),
        ("~~~\n# a\n```\n# a\n~~~\n# b", &["b"]),
        ("````\n# a\n```\n# a\n````\n# b", &["b"]),
        ("```\n# a\n```sh\n# a\n```\n# b", &["b"]),
        ("```\n# a\n````\n# b", &["b"]),
        ("text\n\n    # a\n\n\t# a\n\n   # b", &["b"]),
        ("`` a ``\n# b", &["b"]),
    ] {
        assert_eq!(anchors(page), expected, "{page}");
    }
}
