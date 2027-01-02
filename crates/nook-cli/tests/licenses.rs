//! Tests of `scripts/licenses.py` with a fake `cargo` and a fake `rustc`. Only the workflow runs
//! the real cargo-about.

use std::fs;
use std::path::PathBuf;
use std::process::{Output, Stdio};

use nook_test_support::{TempHome, stderr_of, write_executable};
use serde_json::{Value, json};

const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/licenses.py");
const LINE: &str =
    "================================================================================";

/// Prints `metadata-<target>.json` if there is one, or `metadata.json`. If there is a file
/// `<command>-fails`, that command fails.
const CARGO: &str = "#!/bin/sh\n\
    echo \"$*\" >> \"$HOME/asked\"\n\
    for last; do :; done\n\
    file=\"$HOME/$1.json\"\n\
    [ ! -e \"$HOME/$1-$last.json\" ] || file=\"$HOME/$1-$last.json\"\n\
    cat \"$file\"\n\
    [ ! -e \"$HOME/$1-fails\" ]\n";

/// The kind is null for a normal dependency.
type Dependency = (&'static str, Option<&'static str>);

/// The output goes to `out/licenses.txt`.
struct Release {
    home: TempHome,
}

impl Release {
    /// The crates `c-for-tests` and `c-for-builds` compile C code too, but are not in the program.
    fn new() -> Self {
        let release = Self {
            home: TempHome::new(),
        };
        fs::create_dir(release.path("bin")).expect("the directory should be created");
        write_executable(&release.path("bin/cargo"), CARGO);
        let rustc = "#!/bin/sh\n[ \"$*\" = '--print sysroot' ] && echo \"$HOME/rust\"\n";
        write_executable(&release.path("bin/rustc"), rustc);
        for (name, text) in [
            ("musl", "The text of musl\n"),
            (
                "rust/share/doc/rust/COPYRIGHT-library.html",
                "<h1>The text of Rust</h1>\n\n  \n\n<p>&copy; <b>Ada</b> &amp; Grace</p>\n",
            ),
            (
                "rust/share/doc/rust/licenses/Apache-2.0.txt",
                "Apache for Rust\n",
            ),
            (
                "rust/share/doc/rust/licenses/BSD-2-Clause.txt",
                "BSD for Rust\n",
            ),
            ("rust/share/doc/rust/licenses/MIT.txt", "MIT for Rust\n"),
            (
                "rust/share/doc/rust/licenses/Unicode-3.0.txt",
                "Unicode for Rust\n",
            ),
            (
                "crates/tree-sitter/src/unicode/LICENSE",
                "The text of ICU ©\n",
            ),
        ] {
            release.write(name, text);
        }
        release.write("metadata.json", &release.metadata(&[]).to_string());
        release.write("about.json", &about().to_string());
        release
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.path(name);
        let parent = path.parent().expect("the file is in a directory");
        fs::create_dir_all(parent).expect("the directory should be created");
        fs::write(path, text).expect("the file should be written");
    }

    fn metadata(&self, more: &[Dependency]) -> Value {
        let mut core = vec![
            ("libsqlite3-sys", None),
            ("tree-sitter", None),
            ("small", None),
            ("lonely", None),
        ];
        core.extend(more);
        let graph: [(&str, Vec<Dependency>); 11] = [
            (
                "nook-cli",
                vec![
                    ("nook-core", None),
                    ("small", None),
                    ("c-for-tests", Some("dev")),
                ],
            ),
            ("nook-core", core),
            ("libsqlite3-sys", vec![("cc", Some("build"))]),
            ("tree-sitter", vec![("cc", Some("build"))]),
            ("small", vec![("c-for-builds", Some("build"))]),
            ("lonely", vec![]),
            ("new-c-code", vec![("cc", Some("build"))]),
            ("c-for-tests", vec![("cc", Some("build"))]),
            ("c-for-builds", vec![("cc", Some("build"))]),
            ("cc", vec![]),
            // This workspace member is not in the program.
            ("nook-other", vec![("new-c-code", None)]),
        ];
        let package = |name: &str| {
            let own = name.starts_with("nook-");
            json!({
                "id": format!("id of {name}"),
                "name": name,
                "version": "1.2.3",
                "source": if own { Value::Null } else { json!("registry") },
                "manifest_path": self.path("crates").join(name).join("Cargo.toml"),
            })
        };
        let node = |(name, dependencies): &(&str, Vec<Dependency>)| {
            let dependency = |(name, kind): &Dependency| {
                json!({
                    "pkg": format!("id of {name}"),
                    "dep_kinds": [{ "kind": kind, "target": null }],
                })
            };
            json!({
                "id": format!("id of {name}"),
                "deps": dependencies.iter().map(dependency).collect::<Vec<_>>(),
            })
        };
        json!({
            "packages": graph.iter().map(|(name, _)| package(name)).collect::<Vec<_>>(),
            "resolve": { "nodes": graph.iter().map(node).collect::<Vec<_>>() },
        })
    }

    fn run(&self) -> Output {
        self.run_for(&["nook", "musl", "out/licenses.txt"])
    }

    fn run_for(&self, args: &[&str]) -> Output {
        let tools = std::env::var("PATH").expect("PATH is set");
        let mut script = self.home.command("python3");
        script
            .arg(SCRIPT)
            .args(args)
            .env("PATH", format!("{}:{tools}", self.path("bin").display()))
            .current_dir(self.home.path())
            .stdin(Stdio::null());
        script.output().expect("the script should run")
    }
}

fn library(name: &str) -> Value {
    json!({ "crate": {
        "name": name,
        "version": "1.2.3",
        "repository": format!("https://example.com/{name}"),
        "authors": ["Ada", "Grace"],
    } })
}

fn about() -> Value {
    let mut without_repository = library("lonely");
    without_repository["crate"]["repository"] = Value::Null;
    json!({ "licenses": [
        {
            "name": "Apache License 2.0",
            "id": "Apache-2.0",
            "text": "The text of Apache\n",
            "source_path": "LICENSE-APACHE",
            "used_by": [library("nook-core"), library("small"), library("libsqlite3-sys")],
        },
        {
            "name": "Apache License 2.0",
            "id": "Apache-2.0",
            "text": "The text of nook",
            "source_path": "LICENSE",
            "used_by": [library("nook-cli")],
        },
        {
            "name": "MIT License",
            "id": "MIT",
            "text": "The text of tree-sitter",
            "source_path": "LICENSE",
            "used_by": [library("tree-sitter")],
        },
        {
            "name": "MIT License",
            "id": "MIT",
            "text": "The usual text",
            "source_path": null,
            "used_by": [without_repository],
        },
    ] })
}

fn section(title: &str, text: &str) -> String {
    format!("{LINE}\n{title}\n{LINE}\n\n{text}\n\n")
}

#[test]
fn the_file_has_the_license_of_everything_in_the_program() {
    let release = Release::new();

    let output = release.run();

    assert!(output.status.success(), "{}", stderr_of(&output));
    assert_eq!(
        stderr_of(&output),
        "note: no file with the license MIT in: lonely\n"
    );
    let written = fs::read_to_string(release.path("out/licenses.txt")).expect("there is a file");
    let sections = [
        section(
            "C code: SQLite\nIn the crate libsqlite3-sys 1.2.3\nLicense: public domain",
            "The author disclaims copyright to this source code. In place of a legal notice, here \
             is a\nblessing:\n\n   \
             May you do good and not evil.\n   \
             May you find forgiveness for yourself and forgive others.\n   \
             May you share freely, never taking more than you give.",
        ),
        section(
            "C code: the library tree-sitter\nIn the crate tree-sitter 1.2.3\n\
             License: MIT",
            "Copyright (c) 2018 Max Brunsfeld\n\n\
             The text of this license is among those of the Rust libraries.",
        ),
        section(
            "C code: headers of ICU, for Unicode, in tree-sitter\nIn the crate tree-sitter 1.2.3\n\
             License: the license of ICU",
            "The text of ICU ©",
        ),
        section(
            "The C library musl\nOnly in nook for Linux",
            "The text of musl",
        ),
        section(
            "The standard library of Rust, and the libraries in it",
            "The text of Rust\n\n© Ada & Grace",
        ),
        section(
            "The standard library of Rust: the license Apache-2.0",
            "Apache for Rust",
        ),
        section(
            "The standard library of Rust: the license BSD-2-Clause",
            "BSD for Rust",
        ),
        section(
            "The standard library of Rust: the license MIT",
            "MIT for Rust",
        ),
        section(
            "The standard library of Rust: the license Unicode-3.0",
            "Unicode for Rust",
        ),
        section(
            "Rust libraries\nLicense: Apache License 2.0 (Apache-2.0)\n\n  \
             small 1.2.3  https://example.com/small\n  \
             libsqlite3-sys 1.2.3  https://example.com/libsqlite3-sys",
            "The text of Apache",
        ),
        section(
            "Rust libraries\nLicense: MIT License (MIT)\n\n  \
             tree-sitter 1.2.3  https://example.com/tree-sitter",
            "The text of tree-sitter",
        ),
        section(
            "Rust libraries\nLicense: MIT License (MIT)\n\n  lonely 1.2.3\n    by Ada, Grace\n\n\
             These contain no file with this license, so this is its usual text.",
            "The usual text",
        ),
    ];
    let (_, written) = written.split_at(written.find(LINE).expect("there is a section"));
    assert_eq!(written, sections.concat());
}

#[test]
fn cargo_is_asked_about_all_targets_and_the_agreed_licenses() {
    let release = Release::new();

    assert!(release.run().status.success());

    let asked = fs::read_to_string(release.path("asked")).expect("cargo should run");
    let metadata = "metadata --locked --format-version 1 --filter-platform";
    assert_eq!(
        asked,
        format!(
            "{metadata} aarch64-apple-darwin\n\
             {metadata} aarch64-unknown-linux-musl\n\
             {metadata} x86_64-unknown-linux-musl\n\
             about generate --fail --locked --format json --config scripts/about.toml \
             --manifest-path crates/nook-cli/Cargo.toml\n"
        )
    );
}

#[test]
fn what_is_not_agreed_or_not_known_stops_it() {
    type Damage = fn(&Release);
    let cases: [(Damage, &str); 8] = [
        // What cargo-about does for a license that is not in the list.
        (
            |release| release.write("about-fails", ""),
            "error: `cargo about` failed\n",
        ),
        (
            |release| release.write("metadata-fails", ""),
            "error: `cargo metadata` failed\n",
        ),
        (
            |release| {
                let metadata = release.metadata(&[("new-c-code", None)]);
                let file = "metadata-x86_64-unknown-linux-musl.json";
                release.write(file, &metadata.to_string());
                let mut about = about();
                about["licenses"][0]["used_by"][1] = library("new-c-code");
                release.write("about.json", &about.to_string());
            },
            "error: the crate new-c-code contains C code that scripts/licenses.py does not name, \
             see \"When a new license appears\" in docs/releases.md\n",
        ),
        (
            |release| release.write("about.json", "{ \"licenses\": [] }"),
            "error: cargo-about did not find the crate ",
        ),
        (
            |release| fs::remove_file(release.path("musl")).expect("it should be deleted"),
            "error: could not read a license: ",
        ),
        (
            |release| release.write("musl", " \n"),
            "error: musl is empty\n",
        ),
        (
            |release| release.write("crates/tree-sitter/src/unicode/LICENSE", ""),
            "/crates/tree-sitter/src/unicode/LICENSE is empty\n",
        ),
        (
            |release| release.write("rust/share/doc/rust/licenses/MIT.txt", ""),
            "/rust/share/doc/rust/licenses/MIT.txt is empty\n",
        ),
    ];
    for (damage, says) in cases {
        let release = Release::new();
        damage(&release);

        let output = release.run();

        let error = stderr_of(&output);
        assert_eq!(output.status.code(), Some(1), "{says}: {error}");
        assert!(error.contains(says), "{says}: {error}");
        assert!(!release.path("out").exists(), "{says}");
    }
}

#[test]
fn the_app_has_the_licenses_of_what_is_in_it() {
    let release = Release::new();
    let mut metadata = release.metadata(&[("new-c-code", None)]);
    metadata["packages"][0]["name"] = json!("nook-app");
    release.write("metadata.json", &metadata.to_string());
    let mut about = about();
    let used_by = about["licenses"][0]["used_by"].as_array_mut().unwrap();
    used_by.retain(|user| user["crate"]["name"] != "libsqlite3-sys");
    let args = ["app", "out/licenses.txt"];
    let mut run = |found: Value| {
        about["licenses"][0]["used_by"]
            .as_array_mut()
            .unwrap()
            .push(found);
        release.write("about.json", &about.to_string());
        release.run_for(&args)
    };

    let output = run(library("other"));
    assert!(!output.status.success());
    assert!(stderr_of(&output).ends_with("error: cargo-about did not find the crate gpui\n"));

    let output = run(library("gpui"));
    assert!(output.status.success(), "{}", stderr_of(&output));
    let written = fs::read_to_string(release.path("out/licenses.txt")).expect("there is a file");
    for (part, is_there) in [
        ("The app of nook has the license", true),
        ("C code: the library tree-sitter", true),
        ("The standard library of Rust: the license MIT", true),
        ("\n  gpui 1.2.3  https://example.com/gpui\n", true),
        // cargo-about says that neither is in the app.
        ("C code: SQLite", false),
        ("new-c-code", false),
        ("The C library musl", false),
        ("nook-core", false),
    ] {
        assert_eq!(written.contains(part), is_there, "{part}: {written}");
    }
    let asked = fs::read_to_string(release.path("asked")).expect("cargo should run");
    let asked: Vec<_> = asked.lines().take(2).collect();
    let expected = [
        "metadata --locked --format-version 1 --manifest-path gui/Cargo.toml \
         --filter-platform aarch64-apple-darwin",
        "about generate --fail --locked --format json --config scripts/about.toml \
         --target aarch64-apple-darwin --manifest-path gui/apps/desktop/Cargo.toml",
    ];
    assert_eq!(asked, expected);

    let output = run(library("new-c-code"));
    assert!(!output.status.success());
    let says = "the crate new-c-code contains C code that scripts/licenses.py does not name";
    assert!(stderr_of(&output).contains(says));
}
