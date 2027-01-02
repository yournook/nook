#!/usr/bin/env python3
"""Writes the licenses of everything that is built into nook, or into its app, into one file.

    scripts/licenses.py nook MUSL FILE
    scripts/licenses.py app FILE

MUSL is the file with the license of musl, which the package `musl` of Ubuntu has. FILE of
nook is the same for all targets, so it can name a library that only some of them contain.

cargo-about finds the libraries and their licenses, and fails if one has a license that
scripts/about.toml does not list. It does not know what else is in the program, which is
added here: the C code in the crates, the standard library of Rust, and musl.

Needs Python 3.9, cargo, and cargo-about.
"""

import argparse
import json
import re
import subprocess
import sys
from html.parser import HTMLParser
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
TARGETS = [
    "aarch64-apple-darwin",
    "aarch64-unknown-linux-musl",
    "x86_64-unknown-linux-musl",
]
APP_TARGET = "aarch64-apple-darwin"

SQLITE = """\
The author disclaims copyright to this source code. In place of a legal notice, here is a
blessing:

   May you do good and not evil.
   May you find forgiveness for yourself and forgive others.
   May you share freely, never taking more than you give.
"""

# The crates of tree-sitter do not contain the file with their license, so these lines are from
# its repositories.
MIT_OF = "Copyright (c) {}\n\nThe text of this license is among those of the Rust libraries.\n"

# The C code in each crate that builds some: what it is, its license, and the text. The text
# is a string, or the path of a file in the crate. Without one, the C code has the license of
# its crate, which is among those of the Rust libraries.
C_CODE = {
    "libsqlite3-sys": [("SQLite", "public domain", SQLITE)],
    "tree-sitter": [
        ("the library tree-sitter", "MIT", MIT_OF.format("2018 Max Brunsfeld")),
        (
            "headers of ICU, for Unicode, in tree-sitter",
            "the license of ICU",
            Path("src/unicode/LICENSE"),
        ),
    ],
    "tree-sitter-go": [("the grammar for Go", "the license of the crate", None)],
    "tree-sitter-python": [("the grammar for Python", "the license of the crate", None)],
    "tree-sitter-ruby": [("the grammar for Ruby", "MIT", MIT_OF.format("2016 Rob Rix"))],
    "tree-sitter-typescript": [
        ("the grammars for TypeScript and TSX", "MIT", MIT_OF.format("2017 Max Brunsfeld"))
    ],
}

LINE = "=" * 80


def fail(message):
    sys.exit(f"error: {message}")


def run(*command):
    """The output of a command. Its errors go where those of this script go."""
    done = subprocess.run(command, cwd=REPO, stdout=subprocess.PIPE, encoding="utf-8")
    if done.returncode != 0:
        fail(f"`{' '.join(command[:2])}` failed")
    return done.stdout


def read(path):
    try:
        text = path.read_text(encoding="utf-8")
    except OSError as error:
        fail(f"could not read a license: {error}")
    if not text.strip():
        fail(f"{path} is empty")
    return text


class Page(HTMLParser):
    """The text of a page of HTML."""

    def __init__(self, page):
        super().__init__()
        self.parts = []
        self.feed(page)
        self.close()

    def handle_data(self, data):
        self.parts.append(data)

    def text(self):
        return re.sub(r"\n\s*\n", "\n\n", "".join(self.parts))


def crates_with_c_code(metadata, program):
    """The packages in the program that compile C code, which they do with the crate cc."""
    packages = {package["id"]: package for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    todo = [id for id, package in packages.items() if package["name"] == program]
    seen = set()
    found = []
    while todo:
        id = todo.pop()
        if id in seen:
            continue
        seen.add(id)
        for dependency in nodes[id]["deps"]:
            kinds = [kind["kind"] for kind in dependency["dep_kinds"]]
            # Those of a normal dependency have no name.
            if None in kinds:
                todo.append(dependency["pkg"])
            if "build" in kinds and packages[dependency["pkg"]]["name"] == "cc":
                found.append(packages[id])
    return found


def section(title, text):
    return f"{LINE}\n{title}\n{LINE}\n\n{text.strip()}\n\n"


def c_code(packages):
    sections = []
    for name, package in sorted(packages.items()):
        if name not in C_CODE:
            fail(
                f"the crate {name} contains C code that scripts/licenses.py does not name, "
                'see "When a new license appears" in docs/releases.md'
            )
        for part, license, text in C_CODE[name]:
            if text is None:
                text = f"See {name} {package['version']} among the Rust libraries."
            elif isinstance(text, Path):
                text = read(Path(package["manifest_path"]).parent / text)
            title = f"C code: {part}\nIn the crate {name} {package['version']}\nLicense: {license}"
            sections.append(section(title, text))
    return sections


def rust_libraries(licenses, own):
    """One section for each text, because many libraries have the same."""
    sections = []
    named = set()
    for license in licenses:
        crates = [user["crate"] for user in license["used_by"]]
        crates = [crate for crate in crates if (crate["name"], crate["version"]) not in own]
        if not crates:
            continue
        named.update(crate["name"] for crate in crates)
        title = f"Rust libraries\nLicense: {license['name']} ({license['id']})\n"
        for crate in crates:
            title += f"\n  {crate['name']} {crate['version']}"
            if crate.get("repository"):
                title += f"  {crate['repository']}"
            # Then the text has no names of its own.
            if license["source_path"] is None and crate.get("authors"):
                title += f"\n    by {', '.join(crate['authors'])}"
        if license["source_path"] is None:
            title += "\n\nThese contain no file with this license, so this is its usual text."
            names = ", ".join(crate["name"] for crate in crates)
            print(f"note: no file with the license {license['id']} in: {names}", file=sys.stderr)
        sections.append(section(title, license["text"]))
    return sections, named


def metadata_of(target, *options):
    command = ["cargo", "metadata", "--locked", "--format-version", "1", *options]
    return json.loads(run(*command, "--filter-platform", target))


def own(metadata):
    """Only the crates of this repository come from no registry."""
    packages = [package for package in metadata["packages"] if package["source"] is None]
    return {(package["name"], package["version"]) for package in packages}


def libraries(manifest, own, *options):
    about = run(
        *["cargo", "about", "generate", "--fail", "--locked", "--format", "json"],
        *["--config", "scripts/about.toml", *options, "--manifest-path", manifest],
    )
    return rust_libraries(json.loads(about)["licenses"], own)


def standard_library():
    rust = Path(run("rustc", "--print", "sysroot").strip()) / "share/doc/rust"
    sections = [
        section(
            "The standard library of Rust, and the libraries in it",
            Page(read(rust / "COPYRIGHT-library.html")).text(),
        )
    ]
    for name in ["Apache-2.0", "BSD-2-Clause", "MIT", "Unicode-3.0"]:
        text = read(rust / "licenses" / f"{name}.txt")
        sections.append(section(f"The standard library of Rust: the license {name}", text))
    return sections


def of_nook(musl):
    ours = set()
    with_c_code = {}
    for target in TARGETS:
        metadata = metadata_of(target)
        ours |= own(metadata)
        for package in crates_with_c_code(metadata, "nook-cli"):
            with_c_code[package["name"]] = package
    sections, named = libraries("crates/nook-cli/Cargo.toml", ours)
    # What the C code refers to, and a sign that cargo-about looked at the right program.
    for name in with_c_code:
        if name not in named:
            fail(f"cargo-about did not find the crate {name}")
    return [
        "nook has the license in the file LICENSE. It contains the software below, which has\n"
        "licenses of its own. This file is the same for all systems, so nook for yours may not\n"
        "contain all of it.\n\n",
        *c_code(with_c_code),
        section("The C library musl\nOnly in nook for Linux", read(musl)),
        *standard_library(),
        *sections,
    ]


def of_the_app():
    metadata = metadata_of(APP_TARGET, "--manifest-path", "gui/Cargo.toml")
    manifest = "gui/apps/desktop/Cargo.toml"
    sections, named = libraries(manifest, own(metadata), "--target", APP_TARGET)
    if "gpui" not in named:
        fail("cargo-about did not find the crate gpui")
    # `cargo metadata` also counts what only the apps for other devices need.
    with_c_code = crates_with_c_code(metadata, "nook-app")
    with_c_code = {one["name"]: one for one in with_c_code if one["name"] in named}
    return [
        "The app of nook has the license in the file LICENSE. It contains the software below,\n"
        "which has licenses of its own. Those of its fonts are in the directory Fonts.\n\n",
        *c_code(with_c_code),
        *standard_library(),
        *sections,
    ]


def main():
    parser = argparse.ArgumentParser(description="Collects the licenses for a release.")
    commands = parser.add_subparsers(dest="of", required=True)
    nook = commands.add_parser("nook")
    nook.add_argument("musl", type=Path)
    for command in [nook, commands.add_parser("app")]:
        command.add_argument("file", type=Path)
    arguments = parser.parse_args()

    parts = of_nook(arguments.musl) if arguments.of == "nook" else of_the_app()
    arguments.file.parent.mkdir(parents=True, exist_ok=True)
    arguments.file.write_text("".join(parts), encoding="utf-8")


main()
