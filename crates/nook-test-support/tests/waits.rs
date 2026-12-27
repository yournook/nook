//! Reads the test code of the workspace and refuses shell scripts that wait in a way of
//! their own. See "How a script waits" in the `README.md` of this crate.

use std::fs;
use std::path::{Path, PathBuf};

const HELPERS: &str = "use `wait_until_exists`, `wait_while_exists`, `wait_until_written`, \
                       `wait_while_larger`, `wait_for_window_size`, `wait_for_a_new_second`, \
                       `keep_printing` or `run_until_stopped` of nook-test-support";

/// The longest `sleep` in seconds that a script may run, because nothing ends it when the
/// test is gone.
const LONGEST_SLEEP: f64 = 5.0;

/// The string literals in Rust code, each with its line. Escapes are replaced as far as a
/// script needs it.
fn literals(code: &str) -> Vec<(usize, String)> {
    let chars: Vec<char> = code.chars().collect();
    let at = |index: usize| chars.get(index).copied().unwrap_or('\0');
    let is_name = |c: char| c.is_alphanumeric() || c == '_';
    let mut found = Vec::new();
    let (mut index, mut line) = (0, 1);
    while index < chars.len() {
        let start = index;
        match at(index) {
            '/' if at(index + 1) == '/' => {
                while index < chars.len() && at(index) != '\n' {
                    index += 1;
                }
            }
            '/' if at(index + 1) == '*' => {
                index += 2;
                while index < chars.len() && (at(index), at(index + 1)) != ('*', '/') {
                    index += 1;
                }
                index += 2;
            }
            // A character, but not a lifetime.
            '\'' if at(index + 1) == '\\' => {
                index += 3;
                while index < chars.len() && at(index) != '\'' {
                    index += 1;
                }
                index += 1;
            }
            '\'' if at(index + 2) == '\'' => index += 3,
            '"' => {
                let mut text = String::new();
                index += 1;
                while index < chars.len() && at(index) != '"' {
                    if at(index) != '\\' {
                        text.push(at(index));
                        index += 1;
                        continue;
                    }
                    match at(index + 1) {
                        'n' => text.push('\n'),
                        't' => text.push('\t'),
                        '\n' => {
                            while at(index + 2).is_whitespace() {
                                index += 1;
                            }
                        }
                        other => text.push(other),
                    }
                    index += 2;
                }
                index += 1;
                found.push((line, text));
            }
            'r' if index == 0 || !is_name(at(index - 1)) || at(index - 1) == 'b' => {
                let hashes = chars[index + 1..].iter().take_while(|c| **c == '#').count();
                index += 1;
                if at(index + hashes) == '"' {
                    let begin = index + hashes + 1;
                    index = begin;
                    let ends = |index: usize| {
                        at(index) == '"' && (1..=hashes).all(|hash| at(index + hash) == '#')
                    };
                    while index < chars.len() && !ends(index) {
                        index += 1;
                    }
                    found.push((line, chars[begin..index].iter().collect()));
                    index += 1 + hashes;
                }
            }
            _ => index += 1,
        }
        let read = &chars[start..index.min(chars.len())];
        line += read.iter().filter(|c| **c == '\n').count();
    }
    found
}

/// A word of a script without the quotes and commas around it.
struct Word<'a> {
    text: &'a str,
    /// Whether a command can start here.
    starts: bool,
    offset: usize,
}

fn words(script: &str) -> Vec<Word<'_>> {
    let mut words: Vec<Word<'_>> = Vec::new();
    let mut starts = true;
    let mut offset = 0;
    for part in script.split_inclusive(|c: char| c.is_whitespace() || ";&|()".contains(c)) {
        let whole = part.trim_end_matches(|c: char| c.is_whitespace() || ";&|()".contains(c));
        let text = whole.trim_matches(['"', '\'', ',', '`']);
        if !text.is_empty() {
            let starts = starts || whole.starts_with(['"', '\'']);
            words.push(Word {
                text,
                starts,
                offset,
            });
        }
        let goes_on = ["do", "then", "else", "if", "while", "until", "!", "{", "{{"];
        starts = match part.chars().next_back() {
            Some('\n' | ';' | '&' | '|' | '(') => true,
            _ if whole.is_empty() => starts,
            _ => words.last().is_some_and(|word| word.starts) && goes_on.contains(&text),
        };
        offset += part.len();
    }
    words
}

/// What is wrong with how a script waits.
fn problems(script: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut report = |from: usize, what: &str| {
        let line = script[from..].lines().next().unwrap_or_default();
        found.push(format!("`{}` {what}", line.trim()));
    };
    let words = words(script);

    let mut open: Vec<&Word<'_>> = Vec::new();
    for (index, word) in words.iter().enumerate() {
        match word.text {
            "while" | "until" | "for" if word.starts => open.push(word),
            _ => {}
        }
        let is_last = index + 1 == words.len();
        let closed = if word.text == "done" && word.starts {
            open.pop().into_iter().collect()
        } else if is_last {
            // The rest of the loop is in another literal, or it is no loop.
            std::mem::take(&mut open)
        } else {
            Vec::new()
        };
        for first in closed {
            let inside = || {
                words[..=index]
                    .iter()
                    .filter(|word| word.offset > first.offset)
            };
            let Some(body) = inside().find(|word| word.starts && word.text == "do") else {
                continue;
            };
            let reads = inside().any(|word| word.offset < body.offset && word.text == "read");
            if inside().any(|word| word.text == "sleep") {
                report(
                    first.offset,
                    "is a loop that starts a `sleep` in each round",
                );
            } else if first.text != "for"
                && !reads
                && !script[first.offset..word.offset].contains("{test_is_there}")
            {
                report(
                    first.offset,
                    "is a loop that goes on when the test is gone. If it works and does not \
                     wait, put `test_is_there` into it by the name `{test_is_there}`",
                );
            }
        }
    }

    for pair in words.windows(2) {
        let is_long = |seconds: &str| seconds.parse().is_ok_and(|long: f64| long >= LONGEST_SLEEP);
        if pair[0].text == "sleep" && is_long(pair[1].text) {
            report(pair[0].offset, "goes on when the test is gone");
        }
    }
    // The program `sleep`, whose argument is another literal.
    if script == "sleep" {
        report(0, "goes on when the test is gone");
    }

    // A loop of perl, such as `sleep 1 while 1`.
    let mut offset = 0;
    for statement in script.split_inclusive([';', '\n']) {
        let mut parts = statement.split_whitespace();
        let waits = parts.any(|word| ["sleep", "select"].contains(&word.trim_matches('\'')))
            && parts.next().is_some_and(|word| {
                word.starts_with("undef") || word.trim_matches(',').parse::<f64>().is_ok()
            })
            && parts.any(|word| ["while", "until"].contains(&word));
        if waits && !statement.contains("kill") {
            let indent = statement.len() - statement.trim_start().len();
            report(
                offset + indent,
                "is a loop that goes on when the test is gone",
            );
        }
        offset += statement.len();
    }
    found
}

/// The files in `directory` with test code. Programs are in `bin`.
fn files(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).expect("the directory should be read") {
        let path = entry.expect("the entry should be read").path();
        if path.is_dir() {
            if !path.ends_with("src/bin") {
                files(&path, found);
            }
        } else if path
            .extension()
            .is_some_and(|end| end == "rs" || end == "sh")
        {
            found.push(path);
        }
    }
}

#[test]
fn no_script_of_a_test_waits_in_a_way_of_its_own() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut paths = Vec::new();
    for entry in fs::read_dir(crates).expect("the crates should be listed") {
        for part in ["src", "tests"] {
            let directory = entry.as_ref().unwrap().path().join(part);
            if directory.is_dir() {
                files(&directory, &mut paths);
            }
        }
    }
    assert!(paths.len() > 100, "only {} files were read", paths.len());

    let mut found = Vec::new();
    for path in paths {
        // The first two have loops as examples, and run none of them. The last one has a script of
        // Nook itself, which has to go on when the daemon is gone.
        let examples = [
            "nook-test-support/tests/waits.rs",
            "nook-shell",
            "nook-core/src/during/git_step.rs",
        ];
        if { examples.iter() }.any(|part| path.starts_with(crates.join(part))) {
            continue;
        }
        let text = fs::read_to_string(&path).expect("the file should be read");
        let scripts = if path.extension().is_some_and(|end| end == "sh") {
            vec![(1, text)]
        } else {
            literals(&text)
        };
        let name = path.strip_prefix(crates).unwrap().display();
        for (line, script) in scripts {
            for problem in problems(&script) {
                found.push(format!("crates/{name}:{line}: {problem}"));
            }
        }
    }
    assert!(
        found.is_empty(),
        "scripts of tests wait in a way of their own; {HELPERS}, as the README of that crate \
         says:\n{}",
        found.join("\n")
    );
}

/// The problems in all literals of `code`.
fn problems_in(code: &str) -> Vec<String> {
    let literals = literals(code).into_iter();
    literals.flat_map(|(_, script)| problems(&script)).collect()
}

#[test]
fn loops_that_wait_are_found() {
    for (code, part) in [
        // The one of #328.
        (
            r##"r#"until [ -e "$home/go" ]; do [ -d "$home" ] || exit 1; sleep 0.02; done"#"##,
            "`sleep` in each round",
        ),
        (
            r#""touch here\n\
                while [ ! -e '{gate}' ]; do\n\
                {test_is_there} || exit 1; sleep 0.02; done\n""#,
            "`sleep` in each round",
        ),
        (
            r#""for i in $(seq 50); do echo $i; sleep 0.1; done""#,
            "`sleep` in each round",
        ),
        (
            r#""bash -c 'while :; do sleep 1; done'""#,
            "`sleep` in each",
        ),
        (r#""if x; then until test -e go; do\n""#, "goes on when"),
        (
            r#""[ -e a ] || while [ ! -e b ]; do :; done""#,
            "goes on when",
        ),
        (r#""echo ready; exec sleep 600""#, "goes on when"),
        (r#""perl -e 'exec \"sleep\", \"600\"' &""#, "goes on when"),
        (r#"Command::new("sleep").arg("600")"#, "goes on when"),
        (r#""perl -e 'sleep 1 while 1'""#, "goes on when"),
        (
            r##"r#"select undef, undef, undef, 0.01 until -e $go;"#"##,
            "goes on when",
        ),
    ] {
        let found = problems_in(code);
        assert_eq!(found.len(), 1, "{code}: {found:?}");
        assert!(found[0].contains(part), "{code}: {found:?}");
    }
}

#[test]
fn what_does_not_wait_or_looks_for_the_test_is_accepted() {
    for code in [
        r#""while {test_is_there}; do {} & done""#,
        r#""while [ ! -e end ]; do\n{test_is_there} || exit 1\ngit commit\ndone\n""#,
        r#""while IFS= read -r line; do echo \"$line\"; done""#,
        r#""for part in a b; do touch $part; done""#,
        r#""sleep 0.2""#,
        r#""perl -e 'sleep 1 while kill 0, {}'""#,
        r#""The agent runs for a while; do not sleep until it is done.""#,
        r#"let c = '"'; // while :; do sleep 1; done"#,
        r#"while x { sleep(d); } /* "sleep 600" */"#,
        r#"fn f<'a>(a: &'a str) { while a == "do" {} }"#,
    ] {
        assert_eq!(problems_in(code), [""; 0], "{code}");
    }
}
