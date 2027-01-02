//! Reads the sources, so that no text is left in English and no translation is left over.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use nook_words::Language;
use proc_macro2::{TokenStream, TokenTree};

const LANGUAGES: [(Language, &str); 4] = [
    (Language::Japanese, include_str!("../languages/ja.toml")),
    (Language::Spanish, include_str!("../languages/es.toml")),
    (Language::French, include_str!("../languages/fr.toml")),
    (Language::German, include_str!("../languages/de.toml")),
];

const BY_DAEMON: &str = include_str!("../languages/daemon.txt");

/// Nobody finds these in the code anymore.
const BY_EARLIER: &str = include_str!("../languages/daemon-earlier.txt");

/// What is asked of a translation follows from the text in the code.
struct Text {
    place: String,
    values: BTreeSet<String>,
    is_counted: bool,
}

fn values_in(text: &str) -> BTreeSet<String> {
    let after = text.split('{').skip(1);
    { after.filter_map(|it| it.split_once('}')) }
        .map(|(name, _)| name.to_owned())
        .collect()
}

/// Such as `<approve>`, for which the terminal UI puts in the key. A language can need one twice.
fn keys_in(text: &str) -> BTreeSet<&str> {
    let after = text.split('<').skip(1);
    let inside = after
        .filter_map(|it| it.split_once('>'))
        .map(|(name, _)| name);
    let is_key = |it: &&str| !it.contains(' ');
    inside.filter(is_key).collect()
}

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if path.is_dir() {
            if !matches!(
                name,
                "target" | "tests" | "nook-words" | "Build" | "UITests" | "Generated"
            ) {
                sources(&path, found);
            }
        } else if (is_a(&path, "rs") && name != "tests.rs") || is_a(&path, "swift") {
            found.push(path);
        }
    }
}

fn is_a(file: &Path, kind: &str) -> bool {
    file.extension().is_some_and(|it| it == kind)
}

/// Of a literal as it stands in the code. `None` if it is none of a text.
fn text_of(tree: &TokenTree) -> Option<String> {
    let TokenTree::Literal(literal) = tree else {
        return None;
    };
    let written = literal.to_string();
    let mut rest = written
        .strip_prefix('"')?
        .strip_suffix('"')?
        .chars()
        .peekable();
    let mut text = String::new();
    while let Some(char) = rest.next() {
        if char != '\\' {
            text.push(char);
            continue;
        }
        match rest.next()? {
            'n' => text.push('\n'),
            '\n' => while rest.next_if(|it| it.is_whitespace()).is_some() {},
            same @ ('"' | '\\' | '\'') => text.push(same),
            other => panic!("write the character itself and not \\{other} in {written}"),
        }
    }
    Some(text)
}

fn read(tokens: TokenStream, file: &str, texts: &mut BTreeMap<String, Text>) {
    let trees: Vec<_> = tokens.into_iter().collect();
    for (at, tree) in trees.iter().enumerate() {
        let TokenTree::Group(group) = tree else {
            continue;
        };
        read(group.stream(), file, texts);
        let is_said = at >= 2
            && matches!(&trees[at - 2], TokenTree::Ident(name) if name == "say")
            && matches!(&trees[at - 1], TokenTree::Punct(mark) if mark.as_char() == '!');
        if !is_said {
            continue;
        }
        let inside: Vec<_> = group.stream().into_iter().collect();
        let place = format!("{file}:{}", group.span_open().start().line);
        let literal = |at: usize| inside.get(at).and_then(text_of);
        // `one "...", many "...", count = ...`
        let (text, is_counted) = match literal(0) {
            Some(text) => (Some(text), false),
            None => (literal(4), true),
        };
        let mut text = text.unwrap_or_else(|| panic!("{place} has no text in quotes"));
        let values = values_in(&text);
        if matches!(inside.get(2), Some(TokenTree::Ident(word)) if word == "as") {
            let note = literal(3).unwrap_or_else(|| panic!("{place} has no note in quotes"));
            text = format!("{text} | {note}");
        }
        // Such as `needs_review`, which is for programs.
        let is_raw = |it: &TokenTree| matches!(it, TokenTree::Ident(name) if name == "as_str");
        assert!(
            !inside.iter().any(is_raw),
            "{place}: say the words of a value, and not its name in the protocol"
        );
        let is_name = |name: &String| name.chars().all(|it| it.is_ascii_lowercase() || it == '_');
        assert!(
            values.iter().all(is_name),
            "{place}: a value has only a name"
        );
        let new = Text {
            place,
            values,
            is_counted,
        };
        add(texts, text, new);
    }
}

fn add(texts: &mut BTreeMap<String, Text>, text: String, new: Text) {
    let is_counted = new.is_counted;
    if let Some(before) = texts.insert(text, new) {
        let is_same = before.is_counted == is_counted;
        assert!(
            is_same,
            "{} says it with a number, or another place does",
            before.place
        );
    }
}

/// `say("...")`, `say("... | note")`, and `say(one: "...", many: "...", ...)`.
fn read_swift(source: &str, file: &str, texts: &mut BTreeMap<String, Text>) {
    for (at, _) in source.match_indices("say(") {
        let is_name = |it: char| it.is_alphanumeric() || it == '_' || it == '.';
        let line = source[..at].rsplit('\n').next().unwrap_or_default();
        let is_comment = line.trim_start().starts_with("//");
        if is_comment || line.ends_with(is_name) || line.ends_with("func ") {
            continue;
        }
        let place = format!("{file}:{}", source[..at].matches('\n').count() + 1);
        let literal = |rest: &str| {
            let text = rest.trim_start().strip_prefix('"');
            let text = text.and_then(|it| it.split_once('"')).map(|it| it.0);
            let text = text.unwrap_or_else(|| panic!("{place} has no text in quotes"));
            assert!(!text.contains('\\'), "{place}: a value has only a name");
            text.to_owned()
        };
        let rest = &source[at + "say(".len()..];
        let (text, is_counted) = if rest.trim_start().starts_with("one:") {
            (literal(rest.split_once("many:").unwrap().1), true)
        } else {
            (literal(rest), false)
        };
        let values = values_in(&text);
        let new = Text {
            place,
            values,
            is_counted,
        };
        add(texts, text, new);
    }
}

fn texts() -> BTreeMap<String, Text> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in ["crates", "gui/crates", "gui/apps"] {
        sources(&root.join(dir), &mut files);
    }
    let mut texts = BTreeMap::new();
    for file in files {
        let source = fs::read_to_string(&file).unwrap();
        let name = file.strip_prefix(&root).unwrap().display().to_string();
        if is_a(&file, "swift") {
            read_swift(&source, &name, &mut texts);
        } else if source.contains("say!") {
            // Most files say nothing, and to read all of them as code takes longer.
            read(source.parse().unwrap(), &name, &mut texts);
        }
    }
    for (info, _) in ASKS {
        for (_, text) in asked_by(&root.join(info)) {
            let new = Text {
                place: info.to_owned(),
                values: BTreeSet::new(),
                is_counted: false,
            };
            add(&mut texts, text, new);
        }
    }
    for (file, all) in [("daemon", BY_DAEMON), ("daemon-earlier", BY_EARLIER)] {
        for (line, text) in (1..).zip(all.lines()) {
            texts.entry(text.to_owned()).or_insert_with(|| Text {
                place: format!("languages/{file}.txt:{line}"),
                values: values_in(text),
                is_counted: false,
            });
        }
    }
    texts
}

const IOS: &str = "gui/apps/ios";
const MAC: &str = "gui/apps/desktop";

/// What each app tells the system about itself, and where the other languages of it are.
const ASKS: [(&str, &str); 2] = [
    ("gui/apps/ios/Info.plist", "gui/apps/ios/Nook"),
    (
        "gui/apps/desktop/assets/bundle/Info.plist",
        "gui/apps/desktop/assets/bundle",
    ),
];

/// Why the app wants to use something, with the name that the system has for it. The system asks.
fn asked_by(info: &Path) -> Vec<(String, String)> {
    let info = fs::read_to_string(info).unwrap();
    let keys = info.split("<key>").filter_map(|it| it.split_once("</key>"));
    let asked = keys.filter(|(key, _)| key.ends_with("UsageDescription"));
    asked
        .map(|(key, rest)| {
            let text = rest.split_once("<string>").unwrap().1;
            let text = text.split_once("</string>").unwrap().0;
            (key.to_owned(), text.to_owned())
        })
        .collect()
}

/// The system reads these itself, so they are there a second time.
#[test]
fn the_system_asks_with_the_same_texts() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (info, files) in ASKS {
        let asked = asked_by(&root.join(info));
        assert!(!asked.is_empty(), "{info}");
        let english = [(Language::English, "")];
        for (language, file) in english.into_iter().chain(LANGUAGES) {
            let catalogue: toml::Table = file.parse().unwrap();
            let wanted = asked.iter().map(|(key, text)| {
                let said = catalogue.get(text).and_then(toml::Value::as_str);
                format!("{key:?} = {:?};\n", said.unwrap_or(text))
            });
            let path = root.join(format!(
                "{files}/{}.lproj/InfoPlist.strings",
                language.tag()
            ));
            let there = fs::read_to_string(&path).unwrap_or_default();
            assert_eq!(there, wanted.collect::<String>(), "{}", path.display());
        }
    }
}

/// What is wrong with the forms of a translation, or `None`.
fn problem(language: Language, key: &str, text: &Text, entry: &toml::Value) -> Option<String> {
    let forms: Vec<&str> = match entry {
        toml::Value::String(said) => vec![said],
        toml::Value::Table(forms) => {
            let form = |name| forms.get(name).and_then(toml::Value::as_str);
            vec![form("one")?, form("many")?]
        }
        _ => return Some("is no text".to_owned()),
    };
    let wanted = if text.is_counted && language.has_plural() {
        2
    } else {
        1
    };
    if forms.len() != wanted {
        return Some(format!("needs {wanted} of its forms"));
    }
    for said in forms {
        if values_in(said) != text.values {
            return Some(format!("needs the values {:?}", text.values));
        }
        let key = key.split(" | ").next().unwrap_or(key);
        if keys_in(said) != keys_in(key) {
            return Some(format!("needs the keys {:?}", keys_in(key)));
        }
        // Such as ` at {time}`, which goes behind something else.
        let has_first = said.starts_with(' ') && !key.starts_with(' ');
        if said.trim().is_empty() || has_first || said.trim_end() != said {
            return Some("is empty, or has a space at an end".to_owned());
        }
        if language == Language::Japanese && has_space_beside_japanese(said) {
            return Some("has a space beside Japanese".to_owned());
        }
    }
    None
}

fn has_space_beside_japanese(said: &str) -> bool {
    let chars: Vec<char> = said.chars().collect();
    let is_japanese = |at: usize| chars.get(at).is_some_and(|it| *it >= '\u{3000}');
    let is_latin = |at: usize| {
        let other = chars.get(at);
        other.is_some_and(|it| it.is_ascii_alphanumeric() || "{}`#".contains(*it))
    };
    { chars.iter().enumerate() }
        .filter(|(at, char)| **char == ' ' && *at > 0)
        .any(|(at, _)| {
            is_japanese(at - 1) && is_latin(at + 1) || is_latin(at - 1) && is_japanese(at + 1)
        })
}

#[test]
fn every_text_is_translated_and_every_translation_is_used() {
    let texts = texts();
    for (language, file) in LANGUAGES {
        let catalogue: toml::Table = file.parse().unwrap();
        let mut wrong = Vec::new();
        for (key, text) in &texts {
            let place = &text.place;
            match catalogue.get(key) {
                None => wrong.push(format!(
                    "{} = \"\" # {place}",
                    toml::Value::from(key.as_str())
                )),
                Some(entry) => wrong.extend(
                    problem(language, key, text, entry).map(|it| format!("{key:?} {it} # {place}")),
                ),
            }
        }
        let unused = catalogue.keys().filter(|key| !texts.contains_key(*key));
        wrong.extend(unused.map(|key| format!("{key:?} is not in the code")));
        assert!(
            wrong.is_empty(),
            "{}:\n{}",
            language.name(),
            wrong.join("\n")
        );
    }
}

/// A sentence that the daemon does not say anymore would never be found again.
#[test]
fn the_daemon_says_each_of_its_sentences() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for dir in [
        "nook-core",
        "nook-protocol",
        "nook-client/src/update",
        "nook-cli/src",
        "nook-test-reader",
        "../gui/crates/link",
    ] {
        sources(&root.join(dir), &mut files);
    }
    let code: String = { files.iter() }
        .map(|file| fs::read_to_string(file).unwrap())
        .collect();
    let mut joined = in_one_line(&code);
    let put_together = [
        "run/judgment/test_weakened.rs",
        "run/judgment/tests_not_compared.rs",
        "repository/branch.rs",
        "run/lead/group.rs",
        "service/scheduler/request.rs",
    ];
    let mut put_together = put_together
        .map(|file| {
            in_one_line(&fs::read_to_string(root.join("nook-core/src").join(file)).unwrap())
        })
        .concat();
    for (name, values) in PUT_IN {
        let with = values.iter().map(|value| put_together.replace(name, value));
        put_together = with.collect();
    }
    joined.push_str(&put_together);
    for text in BY_DAEMON.lines() {
        // A list of things can be put together from its parts, and so can a sentence that goes on.
        let words = text.split(['{', '}']).step_by(2);
        let words = words.flat_map(|it| it.split(", ").flat_map(|it| it.split("; ")));
        for words in words.map(|it| it.trim_matches([' ', '(', ')', ':', ',', '.'])) {
            // How a program ended is said in a place of its own.
            let end = words.strip_prefix("the agent ").unwrap_or(words);
            let is_said = joined.contains(words) || joined.contains(end);
            assert!(is_said, "nobody says {words:?} of {text:?}");
        }
    }
}

/// The texts as a person sees them: a long one goes on in the next line of the code.
fn in_one_line(code: &str) -> String {
    let mut parts = code.split("\\\n");
    let mut joined = parts.next().unwrap().to_owned();
    for part in parts {
        joined.push_str(part.trim_start());
    }
    joined.replace("\\\"", "\"")
}

/// What some sentences are put together from.
const PUT_IN: [(&str, &[&str]); 8] = [
    ("{what}", &["a directory", "a file"]),
    ("{action}", &["approved", "pushed"]),
    ("{ignored}", &["ignored", "skipped"]),
    ("{which}", &["a", "another"]),
    ("{plural}", &["", "s"]),
    ("{commit}", &["the base commit", "the commit of the task"]),
    ("{files}", &["another file", "{count} other files"]),
    // With what `Hold::why` says.
    (
        "waiting {}",
        &[
            "waiting for one of {} slots",
            "waiting for memory",
            "waiting for space on the disk",
            "waiting for its turn",
            "waiting because {}",
        ],
    ),
];

/// Such as `Button("Close")`, which would be English for everybody.
#[test]
fn swift_says_every_text() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    sources(&root.join(IOS).join("Nook"), &mut files);
    let mut unsaid = Vec::new();
    for file in files {
        let source = fs::read_to_string(&file).unwrap();
        for (line, text) in (1..).zip(source.lines()) {
            if text.trim_start().starts_with("//") || text.contains("fatalError(") {
                continue;
            }
            let parts: Vec<&str> = text.split('"').collect();
            for (before, inside) in parts.iter().zip(&parts[1..]).step_by(2) {
                let is_said = before.ends_with("say(")
                    || before.ends_with("one: ")
                    || before.ends_with("many: ")
                    // On a line of its own, behind `say(`.
                    || before.trim().is_empty() && text.trim_end().ends_with(',');
                let words = inside.split(|it: char| !it.is_alphabetic());
                let mut words = words.filter(|it| it.len() > 1);
                let is_sentence = inside.starts_with(char::is_uppercase)
                    && words
                        .next()
                        .is_some_and(|it| it[1..].chars().all(char::is_lowercase));
                if is_sentence && !is_said {
                    unsaid.push(format!("{}:{line}: {inside}", file.display()));
                }
            }
        }
    }
    assert!(unsaid.is_empty(), "{}", unsaid.join("\n"));
}

/// The same for the app for the Mac, as far as a text has more than one word.
/// What goes to the terminal is for who starts the program from one.
#[test]
fn the_app_for_the_mac_says_every_text() {
    // For who starts the program, names of fonts, and the daemon of the tests.
    let others = ["main.rs", "lib.rs", "home.rs", "fonts.rs", "fake.rs"];
    assert_says_every_text(&format!("{MAC}/src"), &others);
}

#[test]
fn the_terminal_ui_says_every_text() {
    // What only the tests have.
    assert_says_every_text(
        "crates/nook-tui/src",
        &[
            "fixtures",
            "fixtures.rs",
            "golden.rs",
            "clicks.rs",
            "pull_request_tests.rs",
        ],
    );
}

/// `others` are files and directories that say nothing to a person.
fn assert_says_every_text(dir: &str, others: &[&str]) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    sources(&root.join(dir), &mut files);
    let is_other = |file: &Path| {
        let mut parts = file.iter().filter_map(|it| it.to_str());
        parts.any(|part| others.contains(&part))
    };
    files.retain(|file| !is_other(file.strip_prefix(root.join(dir)).unwrap()));
    assert!(!files.is_empty(), "{dir}");
    let mut unsaid = Vec::new();
    for file in files {
        let source = fs::read_to_string(&file).unwrap();
        find_unsaid(
            source.parse().unwrap(),
            &file.display().to_string(),
            &mut unsaid,
        );
    }
    assert!(unsaid.is_empty(), "{}", unsaid.join("\n"));
}

fn find_unsaid(tokens: TokenStream, file: &str, unsaid: &mut Vec<String>) {
    let trees: Vec<_> = tokens.into_iter().collect();
    for (at, tree) in trees.iter().enumerate() {
        let name = |back: usize| match at.checked_sub(back).map(|at| &trees[at]) {
            Some(TokenTree::Ident(name)) => name.to_string(),
            _ => String::new(),
        };
        match tree {
            // An attribute, such as `#[expect(..., reason = "...")]`, a test, and for which keys.
            TokenTree::Group(group) => {
                let inside = group.stream().to_string();
                let is_attribute = at > 0
                    && matches!(&trees[at - 1], TokenTree::Punct(mark) if "#!".contains(mark.as_char()))
                    && inside.starts_with(char::is_lowercase)
                    && !matches!(&*name(2), "format" | "vec");
                let is_said = matches!(&*name(2), "say" | "eprintln");
                let is_read = !matches!(&*name(1), "tests" | "key_context");
                if !is_said && is_read && !is_attribute {
                    find_unsaid(group.stream(), file, unsaid);
                }
            }
            TokenTree::Literal(literal) => {
                let text = literal.to_string();
                let text = text.trim_matches('"');
                let is_sentence = text.starts_with(char::is_uppercase)
                    && text.contains(' ')
                    && !text.contains("&&")
                    && !text.starts_with("Find > ");
                if is_sentence {
                    unsaid.push(format!("{file}:{}: {text}", literal.span().start().line));
                }
            }
            _ => {}
        }
    }
}
