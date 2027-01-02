#!/bin/sh
# Installs nook for the user who runs it, without sudo:
#
#     curl -fsSL https://github.com/yournook/nook/releases/latest/download/install.sh | sh
#
# It downloads the file for this system and processor from the release, compares its
# checksum, tries the program, and only then puts it into ~/.local/bin, in one step. If
# anything is wrong before that, it exits with an error, and a nook that is there stays.
#
# NOOK_INSTALL_DIR   another directory, as an absolute path
# NOOK_VERSION       another version than the latest, such as 0.1.0
# NOOK_DOWNLOAD_URL  the address of a directory with the files of a release, such as
#                    file:///tmp/files, instead of the one on GitHub
#
# It has to work with the sh of macOS (bash 3.2) and of Debian (dash).
set -eu

fail() {
    echo "error: $1" >&2
    exit 1
}

download() {
    # A redirect never leads to an address without encryption.
    curl --fail --silent --show-error --location --proto-redir =https \
        --output "$tmp/$1" "$url/$1" || fail "could not download $url/$1"
}

main() {
    dir="${NOOK_INSTALL_DIR:-${HOME:?is not set}/.local/bin}"
    case "$dir" in
        /*) ;;
        *) fail "NOOK_INSTALL_DIR is not an absolute path: $dir" ;;
    esac
    # `mv` would put the program into it.
    [ ! -d "$dir/nook" ] || fail "$dir/nook is a directory"

    system="$(uname -s)"
    machine="$(uname -m)"
    case "$system" in
        Darwin)
            system=apple-darwin
            # A shell that runs under Rosetta says x86_64 on Apple silicon.
            [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ] ||
                fail "nook needs a Mac with Apple silicon, and this one has a processor from Intel"
            machine=arm64
            ;;
        Linux) system=unknown-linux-musl ;;
        *) fail "nook runs only on macOS and Linux, not on $system" ;;
    esac
    case "$machine" in
        arm64 | aarch64) machine=aarch64 ;;
        x86_64 | amd64) machine=x86_64 ;;
        *) fail "there is no nook for the processor $machine, only for ARM (64 bits) and x86-64" ;;
    esac
    file="nook-$machine-$system.tar.gz"

    url="${NOOK_DOWNLOAD_URL:-}"
    if [ -z "$url" ]; then
        url=https://github.com/yournook/nook/releases
        case "${NOOK_VERSION:-latest}" in
            latest) url="$url/latest/download" ;;
            *) url="$url/download/v${NOOK_VERSION#v}" ;;
        esac
    fi

    command -v curl >/dev/null || fail "curl is not installed"
    if command -v sha256sum >/dev/null; then
        sum=sha256sum
    elif command -v shasum >/dev/null; then
        sum="shasum -a 256"
    else
        fail "neither sha256sum nor shasum is installed"
    fi

    new=""
    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp" ${new:+"$new"}' EXIT
    # Without these, dash would not run the line above when it is stopped.
    trap 'exit 129' HUP
    trap 'exit 130' INT
    trap 'exit 143' TERM

    echo "Downloading $url/$file"
    download SHA256SUMS
    download "$file"
    expected="$(awk -v file="$file" '$2 == file { print $1 }' "$tmp/SHA256SUMS")"
    [ -n "$expected" ] || fail "SHA256SUMS has no checksum for $file"
    # shellcheck disable=SC2086 # a command and its options
    actual="$($sum <"$tmp/$file")"
    actual="${actual%% *}"
    [ "$actual" = "$expected" ] ||
        fail "the checksum of $file is $actual, but SHA256SUMS says $expected"
    tar -xzf "$tmp/$file" -C "$tmp" nook || fail "could not unpack $file"
    version="$("$tmp/nook" --version)" ||
        fail "the downloaded nook does not run here; if programs cannot run in $tmp, set TMPDIR to a directory where they can"

    # First next to the old one, because only a rename in one directory replaces it in one
    # step, also while it runs.
    mkdir -p "$dir"
    new="$(mktemp "$dir/.nook.XXXXXX")"
    cp "$tmp/nook" "$new"
    chmod 755 "$new"
    mv -f "$new" "$dir/nook"

    echo "Installed $version as $dir/nook"
    case ":$PATH:" in
        *":$dir:"*) ;;
        *)
            echo
            echo "$dir is not in your PATH. Add this line to the file that your login shell reads, such as ~/.zprofile or ~/.profile, and open a new terminal:"
            echo
            echo "    export PATH=\"$dir:\$PATH\""
            ;;
    esac
}

# At the end, so that nothing happens if the download of this script itself breaks off.
main
