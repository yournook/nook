use std::fmt::Write as _;
use std::time::{Duration, Instant};

use super::{Change, FileDiff, LineKind, Patch};

fn only(patch: &str) -> FileDiff {
    let mut files = Patch::parse(patch.as_bytes()).files;
    assert_eq!(files.len(), 1, "{files:#?}");
    files.remove(0)
}

/// The sign, both numbers, and the text with its marks in brackets.
fn shown(file: &FileDiff) -> Vec<String> {
    let lines = file.hunks.iter().flat_map(|hunk| &hunk.lines);
    let number = |it: Option<u32>| it.map_or_else(|| "-".to_owned(), |it| it.to_string());
    lines
        .map(|line| {
            let sign = match line.kind {
                LineKind::Context => ' ',
                LineKind::Added => '+',
                LineKind::Removed => '-',
            };
            let mut text = line.text.clone();
            for mark in line.marks.iter().rev() {
                text.insert(mark.end, ']');
                text.insert(mark.start, '[');
            }
            format!("{sign}{} {} {text}", number(line.old), number(line.new))
        })
        .collect()
}

#[test]
fn lines_have_their_numbers_and_the_words_that_changed() {
    let file = only(
        "diff --git a/src/a.rs b/src/a.rs\n\
         index 1..2 100644\n\
         --- a/src/a.rs\n\
         +++ b/src/a.rs\n\
         @@ -10,4 +10,5 @@ fn main() {\n\
         \x20same\n\
         -    let old = run(1, 2);\n\
         -gone\n\
         +    let new = run(1, 2);\n\
         +\n\
         +entirely different\n\
         \x20end\n\
         @@ -30 +31 @@\n\
         -a\n\
         +b\n",
    );
    assert_eq!(
        (file.path.as_str(), file.change),
        ("src/a.rs", Change::Modified)
    );
    assert_eq!((file.added, file.removed), (4, 3));
    assert_eq!(file.hunks[0].heading, "fn main() {");
    let expected = [
        " 10 10 same",
        "-11 -     let [old] = run(1, 2);",
        "-12 - gone",
        "+- 11     let [new] = run(1, 2);",
        "+- 12 ",
        "+- 13 entirely different",
        " 13 14 end",
        "-30 - a",
        "+- 31 b",
    ];
    assert_eq!(shown(&file), expected);
    assert_eq!(file.find(13), Some((0, 5)));
    assert_eq!(file.find(99), None);
}

#[test]
fn a_changed_line_goes_with_the_one_that_is_most_like_it() {
    let file = only(
        "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1,2 @@\n\
         -call(first, second);\n\
         +// Something new is here.\n\
         +call(first, third);\n",
    );
    let expected = [
        "-1 - call(first, [second]);",
        "+- 1 // Something new is here.",
        "+- 2 call(first, [third]);",
    ];
    assert_eq!(shown(&file), expected);
}

#[test]
fn languages_without_spaces_are_marked_by_character() {
    let file = only(
        "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n\
         -今日は良い天気です\n\
         +今日は悪い天気です\n",
    );
    let expected = ["-1 - 今日は[良]い天気です", "+- 1 今日は[悪]い天気です"];
    assert_eq!(shown(&file), expected);
}

#[test]
fn a_line_that_looks_like_a_header_is_still_a_line() {
    let file = only(
        "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,2 +1,2 @@\n\
         --- a/old\n\
         +++ b/new\n\
         \x20diff --git a/x b/x\n",
    );
    assert_eq!(file.hunks[0].lines.len(), 3);
    assert_eq!(file.hunks[0].lines[2].text, "diff --git a/x b/x");
}

#[test]
fn files_come_and_go_and_change_their_mode() {
    let patch = Patch::parse(
        b"3\t0\tnew.rs\n\n\
          diff --git a/new.rs b/new.rs\nnew file mode 100644\nindex 0..1\n\
          --- /dev/null\n+++ b/new.rs\n@@ -0,0 +1 @@\n+a\n\\ No newline at end of file\n\
          diff --git a/old.rs b/old.rs\ndeleted file mode 100644\nindex 1..0\n\
          --- a/old.rs\n+++ /dev/null\n@@ -1 +0,0 @@\n-a\n\
          diff --git a/run.sh b/run.sh\nold mode 100644\nnew mode 100755\n\
          diff --git a/a.png b/a.png\nindex 1..2 100644\nGIT binary patch\nliteral 3\nKcmZ\n\n\
          diff --git a/one.rs b/two.rs\nsimilarity index 90%\nrename from one.rs\nrename to two.rs\n",
    );
    let changes = patch.files.iter().map(|file| (file.name(), file.change));
    let expected = [
        ("new.rs", Change::Added),
        ("old.rs", Change::Deleted),
        ("run.sh", Change::Modified),
        ("a.png", Change::Modified),
        ("one.rs → two.rs", Change::Renamed),
    ];
    let expected = expected.map(|(name, change)| (name.to_owned(), change));
    assert_eq!(changes.collect::<Vec<_>>(), expected);
    assert!(patch.files[0].hunks[0].lines[0].lacks_newline);
    let modes = ("100644".to_owned(), "100755".to_owned());
    assert_eq!(patch.files[2].modes, Some(modes));
    assert!(patch.files[3].is_binary);
    assert!(patch.file("two.rs").is_some());
}

#[test]
fn names_and_text_that_are_not_plain_are_readable_and_harmless() {
    let patch = Patch::parse(
        b"diff --git \"a/\\346\\227\\245 \\\"x\\\".md\" \"b/\\346\\227\\245 \\\"x\\\".md\"\n\
          --- \"a/\\346\\227\\245 \\\"x\\\".md\"\n+++ \"b/\\346\\227\\245 \\\"x\\\".md\"\n\
          @@ -1 +1 @@\n-\xff\xfe\n+\te\xe2\x80\xaevil\n",
    );
    let file = &patch.files[0];
    assert_eq!(file.path, "日 \"x\".md");
    assert_eq!(file.hunks[0].lines[0].text, "\u{fffd}\u{fffd}");
    assert_eq!(file.hunks[0].lines[1].text, "    e\\u{202e}vil");
}

#[test]
fn line_breaks_of_windows_are_shown_only_if_they_changed() {
    let hunk = |lines: &str| {
        only(&format!("diff --git a/a b/a\n@@ -1 +1 @@\n{lines}")).hunks[0]
            .lines
            .iter()
            .map(|line| line.text.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(hunk("-a\r\n+b\r\n"), ["a", "b"]);
    assert_eq!(hunk("-a\n+a\r\n"), ["a", "a\\u{d}"]);
}

#[test]
fn what_is_no_patch_does_not_fail() {
    for bytes in [
        &b""[..],
        b"no patch",
        b"@@ -1 +1 @@\n+a\n",
        b"diff --git \n@@ -1,9 +1,9 @@\n+a",
        b"diff --git a/a b/a\n@@ -4294967295 +4294967295,2 @@\n+a\n+b\n-c\n",
        b"diff --git \"a/\\ \"b/\\\n@@ -x +y @@\n",
    ] {
        let _ = Patch::parse(bytes);
    }
}

/// In a build without optimizations, on a busy machine.
#[test]
fn a_huge_patch_is_fast() {
    let mut patch = String::from("diff --git a/a b/a\n@@ -1,25000 +1,25000 @@\n");
    for line in 0..25_000 {
        writeln!(patch, "-    let value_{line} = compute(first, {line});").unwrap();
    }
    for line in 0..25_000 {
        writeln!(patch, "+    let value_{line} = compute(second, {line});").unwrap();
    }
    let start = Instant::now();
    let file = only(&patch);
    assert_eq!((file.added, file.removed), (25_000, 25_000));
    assert!(!file.hunks[0].lines[49_999].marks.is_empty());
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "{:?}",
        start.elapsed()
    );
}
