use super::PathPattern;

#[test]
fn a_pattern_matches_these_paths_and_not_those() {
    let rows: &[(&str, &[&str], &[&str])] = &[
        ("*.md", &["a.md", ".md"], &["docs/a.md", "a.mdx"]),
        ("docs/*", &["docs/a.md"], &["docs/spec/a.md", "docs"]),
        (
            "crates/*/Cargo.toml",
            &["crates/core/Cargo.toml"],
            &["crates/Cargo.toml", "crates/a/b/Cargo.toml"],
        ),
        (
            "docs/spec/**",
            &["docs/spec/a.md", "docs/spec/b/c.md", "docs/spec/a\nb.md"],
            &["docs/specs/a.md", "docs/a.md", "other/docs/spec/a.md"],
        ),
        (
            "**/*.sql",
            &["a.sql", "db/a.sql", "db/new/a.sql"],
            &["a.sql.md"],
        ),
        ("db/**/a.sql", &["db/a.sql", "db/x/y/a.sql"], &["a.sql"]),
        ("**", &["a", "a/b/c"], &[]),
        (
            "Cargo.lock",
            &["Cargo.lock"],
            &["crates/Cargo.lock", "Cargo.lock.bak", "Cargo_lock"],
        ),
        (
            "docs/spec",
            &["docs/spec/a.md", "docs/spec/b/c.md", "docs/spec"],
            &["docs/spec.md", "docs/a.md"],
        ),
        (
            "docs/spec/",
            &["docs/spec/a.md", "docs/spec/b/c.md"],
            &["docs/spec", "docs/spec.md"],
        ),
        (
            "crates/*/",
            &["crates/core/a.rs", "crates/core/src/a.rs"],
            &["crates/README.md"],
        ),
        ("app/[[]id[]]/**", &["app/[id]/page.tsx"], &["app/i/a"]),
        ("a[*].md", &["a*.md"], &["ab.md"]),
        ("a?.md", &["a*.md", "ab.md"], &["a.md", "a/.md"]),
        ("docs/*", &["docs/[a].md", "docs/*", "docs/{a,b}"], &[]),
        ("v[12]/a", &["v1/a", "v2/a"], &["v3/a"]),
        ("docs/spec/**", &["Docs/SPEC/a.md"], &[]),
        ("README.md", &["readme.MD"], &[]),
        ("仕様/*.md", &["仕様/画面.md"], &["仕様/画面/一覧.md"]),
        ("仕様?.md", &["仕様書.md"], &["仕様.md", "仕様書類.md"]),
        ("[仕様].md", &["仕.md"], &["書.md"]),
    ];
    for (pattern, matching, others) in rows {
        let parsed: PathPattern = pattern.parse().expect("the pattern is valid");
        for path in *matching {
            assert!(parsed.matches(path), "{pattern:?} should match {path:?}");
        }
        for path in *others {
            assert!(!parsed.matches(path), "{pattern:?} matches {path:?}");
        }
    }
}

#[test]
fn a_text_that_can_match_no_path_is_not_a_pattern() {
    for text in [
        "",
        "/",
        "/docs",
        "./docs",
        "docs/../a",
        "docs//a",
        "docs//",
        ".",
        "[a",
        "a***",
        "a**b",
        "a.{yml,yaml}",
        r"\[a\]",
    ] {
        let parsed = text.parse::<PathPattern>();
        assert!(parsed.is_err(), "{text:?} gives {parsed:?}");
    }
}

#[test]
fn patterns_are_the_same_only_with_the_same_text() {
    let pattern = |text: &str| text.parse::<PathPattern>().unwrap();
    assert_eq!(pattern("src/*.rs"), pattern("src/*.rs"));
    assert_ne!(pattern("src/*.rs"), pattern("src/*.toml"));
}
