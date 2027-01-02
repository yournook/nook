#!/bin/bash
# Makes nook.app in DIRECTORY, in place of one that is there, and does not open it:
#
#     bundle.sh DIRECTORY           the app of the person, which opens ~/.nook
#     bundle.sh DIRECTORY --trial   one that needs NOOK_APP_HOME, and that macOS takes for another app
#     bundle.sh DIRECTORY --release LICENSES
#
# The last one is for .github/workflows/release.yml, which sets NOOK_RELEASE. LICENSES is the file
# that scripts/licenses.py wrote. `nook self update` replaces only such an app.
#
# Quit the app before it is replaced. The signature holds only for this build, so macOS can ask
# again whether nook may use the local network and show notifications.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
gui=$(cd "$here/../.." && pwd)
release=
case "${2-}" in
  '') features=(--features installed) ;;
  --trial) features=() ;;
  --release)
    release=1
    features=(--features installed)
    [ -s "${3-}" ] || { echo "There are no licenses of the libraries in ${3-}" >&2; exit 2; }
    ;;
  *) echo "Not known: $2" >&2; exit 2 ;;
esac
if [ "$release" != "${NOOK_RELEASE-}" ]; then
  echo "NOOK_RELEASE and --release go together, and only in the workflow" >&2
  exit 2
fi
directory=${1:?Say in which directory nook.app goes.}
mkdir -p "$directory"
directory=$(cd "$directory" && pwd)

plist=$here/assets/bundle/Info.plist
MACOSX_DEPLOYMENT_TARGET=$(/usr/libexec/PlistBuddy -c 'Print LSMinimumSystemVersion' "$plist")
export MACOSX_DEPLOYMENT_TARGET
cargo build --manifest-path "$gui/Cargo.toml" --package nook-app --bin nook-app \
  --release --locked ${features[@]+"${features[@]}"}
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$gui/Cargo.toml" | head -n 1)

# Made aside, so that a build that fails leaves the app that is there.
made=$(mktemp -d "$directory/.nook-app.XXXXXX")
trap 'rm -rf "$made"' EXIT
contents=$made/nook.app/Contents
mkdir -p "$contents/MacOS" "$contents/Resources/Fonts"
cp "$gui/target/release/nook-app" "$contents/MacOS/nook"
cp -R "$here/assets/bundle/nook.icns" "$here"/assets/bundle/*.lproj "$contents/Resources/"
# The other fonts are in the program, and their licenses are here.
cp "$here"/assets/fonts/LINESeedJP-*.ttf "$here"/assets/fonts/*.txt "$contents/Resources/Fonts/"
cp "$plist" "$contents/Info.plist"
set_value() { /usr/libexec/PlistBuddy -c "Set $1 $2" "$contents/Info.plist"; }
set_value CFBundleShortVersionString "$version"
set_value CFBundleVersion "$version"
if [ "${2-}" = --trial ]; then
  set_value CFBundleIdentifier dev.yournook.nook.trial
  set_value CFBundleName 'nook trial'
  # The links are for the app of the person.
  /usr/libexec/PlistBuddy -c 'Delete CFBundleURLTypes' "$contents/Info.plist"
fi
if [ -n "$release" ]; then
  cp "$gui/../LICENSE" "$contents/Resources/LICENSE"
  cp "$3" "$contents/Resources/THIRD-PARTY-LICENSES.txt"
  /usr/libexec/PlistBuddy -c 'Add NookRelease string 1' "$contents/Info.plist"
fi
codesign --force --sign - "$made/nook.app"
codesign --verify --strict "$made/nook.app"

rm -rf "$directory/nook.app"
mv "$made/nook.app" "$directory/nook.app"
echo "$directory/nook.app"
