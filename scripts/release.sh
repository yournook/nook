#!/usr/bin/env bash
# What .github/workflows/release.yml needs to make the draft of a release:
#
#     scripts/release.sh tag REF RUN
#     scripts/release.sh check PROGRAM
#     scripts/release.sh package PROGRAM TARGET DIRECTORY LICENSES
#     scripts/release.sh package-app APP DIRECTORY
#     scripts/release.sh package-image APP DIRECTORY
#     scripts/release.sh check-image DIRECTORY
#     scripts/release.sh assemble DIRECTORY
#     scripts/release.sh notes TAG
#     scripts/release.sh draft TAG DIRECTORY
#
# `tag` prints the tag of the release for the Git ref that started the run RUN. For a tag,
# it is that one, which has to be the version in Cargo.toml after a `v`. For a branch
# release-test/..., it is a name for a test, which is no version.
#
# `check` fails if PROGRAM is not nook in this version, or if it is a build for developers,
# which does not open ~/.nook.
#
# `package` puts PROGRAM, which was built for TARGET, into an archive in DIRECTORY, with the
# license of Nook and with LICENSES, the file that scripts/licenses.py wrote.
#
# `package-app` does the same for APP, a nook.app that gui/apps/desktop/bundle.sh made for a
# release, which has the licenses in it.
#
# `package-image` makes a disk image of the same app, for a person to drag it into the
# directory for applications, and `check-image` opens the one in DIRECTORY and fails if the
# app in it is not nook in this version. Both need macOS.
#
# `assemble` adds what else a release has to the archives in DIRECTORY: install.sh, the
# formula for Homebrew, and the checksums of all files.
#
# `notes` prints the notes of a release: the subjects of the commits since the last one.
#
# `draft` makes the draft of a release on GitHub with the files in DIRECTORY. Nothing here
# publishes one.
set -euo pipefail
# So that the files are in the same order everywhere.
export LC_ALL=C

root="$(cd "$(dirname "$0")/.." && pwd)"
# Only the version of the workspace is at the beginning of a line.
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml")"
targets=(aarch64-apple-darwin aarch64-unknown-linux-musl x86_64-unknown-linux-musl)
app=nook-app-aarch64-apple-darwin.tar.gz
image=nook-app-aarch64-apple-darwin.dmg

fail() {
    echo "error: $1" >&2
    exit 1
}

tag() {
    case "$1" in
        "refs/tags/v$version") echo "v$version" ;;
        refs/tags/*) fail "the tag ${1#refs/tags/} is not v$version, the version in Cargo.toml" ;;
        refs/heads/release-test/*) echo "test-v$version-$2" ;;
        *) fail "$1 is neither a tag nor a branch release-test/..." ;;
    esac
}

check() {
    local says
    says="$("$1" --version)"
    [ "$says" = "nook $version" ] || fail "$1 says that it is $says, and not nook $version"
}

package() {
    [ -s "$4" ] || fail "there are no licenses of the libraries in $4"
    # Not local, because the trap runs after this function.
    stage="$(mktemp -d)"
    trap 'rm -rf "$stage"' EXIT
    cp "$1" "$stage/nook"
    chmod 755 "$stage/nook"
    cp "$root/LICENSE" "$stage/LICENSE"
    cp "$4" "$stage/THIRD-PARTY-LICENSES.txt"
    mkdir -p "$3"
    # Without the variable, the tar of macOS can add files such as ._nook.
    COPYFILE_DISABLE=1 tar -czf "$3/nook-$2.tar.gz" -C "$stage" nook LICENSE THIRD-PARTY-LICENSES.txt
}

# Fails if APP is not the one of this release with its licenses.
check-app() {
    local about="$1/Contents/Info.plist"
    grep -q '<key>NookRelease</key>' "$about" || fail "$1 was not built for a release"
    grep -qF "<string>$version</string>" "$about" || fail "$1 is not nook $version"
    [ -s "$1/Contents/Resources/THIRD-PARTY-LICENSES.txt" ] ||
        fail "there are no licenses of the libraries in $1"
}

package-app() {
    check-app "$1"
    mkdir -p "$2"
    COPYFILE_DISABLE=1 tar -czf "$2/$app" -C "$(dirname "$1")" nook.app
}

package-image() {
    check-app "$1"
    # Not local, because the trap runs after this function.
    stage="$(mktemp -d)"
    trap 'rm -rf "$stage"' EXIT
    # Keeps what the signature is about.
    ditto "$1" "$stage/nook.app"
    ln -s /Applications "$stage/Applications"
    mkdir -p "$2"
    hdiutil create -quiet -ov -volname nook -fs HFS+ -format UDZO -srcfolder "$stage" "$2/$image"
}

check-image() {
    mounted="$(mktemp -d)"
    trap 'hdiutil detach -quiet "$mounted" || true; rmdir "$mounted"' EXIT
    hdiutil attach -quiet -readonly -nobrowse -noautoopen -mountpoint "$mounted" "$1/$image"
    check "$mounted/nook.app/Contents/MacOS/nook"
    codesign --verify --strict "$mounted/nook.app"
    [ "$(readlink "$mounted/Applications")" = /Applications ] ||
        fail "$image does not lead to the directory for applications"
}

# Prints the checksums of the files in the current directory that are given.
sums() {
    if command -v sha256sum >/dev/null; then
        sha256sum "$@"
    else
        shasum -a 256 "$@"
    fi
}

assemble() {
    local target sum formula
    cd "$1"
    formula="$(<"$root/scripts/nook.rb")"
    formula="${formula//@VERSION@/$version}"
    for target in "${targets[@]}"; do
        [ -f "nook-$target.tar.gz" ] || fail "there is no nook-$target.tar.gz"
        sum="$(sums "nook-$target.tar.gz")"
        formula="${formula//@$target@/${sum%% *}}"
    done
    [ -f "$app" ] || fail "there is no $app"
    [ -f "$image" ] || fail "there is no $image"
    # Without the comment about the template.
    sed '/^#/d' <<<"$formula" >nook.rb
    cp "$root/scripts/install.sh" install.sh
    sums install.sh nook.rb nook-*.tar.gz "$image" >SHA256SUMS
}

notes() {
    local previous
    if previous="$(git -C "$root" describe --tags --abbrev=0 --match 'v[0-9]*' --exclude "$1" HEAD 2>/dev/null)"; then
        echo "Changes since $previous:"
        echo
        git -C "$root" log --no-merges --format='- %s' "$previous..HEAD"
    else
        echo "The first release of nook."
    fi
}

draft() {
    local options=(--draft --title "nook ${1#v}" --notes-file -)
    # It would not replace the files of a release that people already use. A draft may have
    # notes that a person has changed.
    if gh release view "$1" >/dev/null 2>&1; then
        fail "there is a release or a draft for $1 already; if it is a draft, delete it and run this again"
    fi
    case "$1" in
        v*) options+=(--verify-tag) ;;
        # If somebody publishes the draft of a test by mistake, it is not the latest release.
        *) options+=(--prerelease) ;;
    esac
    notes "$1" | gh release create "$1" "${options[@]}" "$2"/*
}

case "$#:${1:-}" in
    3:tag | 2:check | 5:package | 3:package-app | 3:package-image | 2:check-image | 2:assemble | 2:notes | 3:draft) "$@" ;;
    *)
        echo "usage: scripts/release.sh tag REF RUN | check PROGRAM | package PROGRAM TARGET DIRECTORY LICENSES | package-app APP DIRECTORY | package-image APP DIRECTORY | check-image DIRECTORY | assemble DIRECTORY | notes TAG | draft TAG DIRECTORY" >&2
        exit 64
        ;;
esac
