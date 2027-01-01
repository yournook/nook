#!/bin/sh
# Builds what the app calls in Rust, and the Swift side of it. Xcode runs this before each build.
# `NOOK_RUST_PROFILE=dev` is faster to build, and slower to run.
set -eu

case "${PLATFORM_NAME:-iphoneos}" in
iphonesimulator) target=aarch64-apple-ios-sim ;;
*) target=aarch64-apple-ios ;;
esac
profile="${NOOK_RUST_PROFILE:-release}"
folder="$profile"
[ "$profile" = dev ] && folder=debug
products="${BUILT_PRODUCTS_DIR:-}"

# What Xcode sets is for the app, and some of this is built for the Mac. `DEVELOPER_DIR` stays, so
# that all of it is built with the Xcode that builds the app.
unset SDKROOT LIBRARY_PATH LD 2>/dev/null || true
export IPHONEOS_DEPLOYMENT_TARGET=18.0
export PATH="$HOME/.cargo/bin:$PATH"

cd "$(dirname "$0")/../.."
out=apps/ios/Build
library="target/$target/$folder/libnook_app_ffi.a"
mkdir -p "$out/include"

cargo build --locked -p nook-app-ffi --lib --profile "$profile" --target "$target"
# It reads the names of the functions from the library.
cargo run --locked -q -p nook-app-ffi --features bindgen --bin nook-app-bindgen -- \
    generate --language swift --no-format --out-dir "$out/swift" "$library"

# A file that did not change is not compiled again.
keep() {
    cmp -s "$1" "$2" || cp "$1" "$2"
}
keep "$out/swift/nook_app_ffi.swift" "$out/Nook.swift"
keep "$out/swift/nook_app_ffiFFI.h" "$out/include/nook_app_ffiFFI.h"
keep "$out/swift/nook_app_ffiFFI.modulemap" "$out/include/module.modulemap"
if [ -n "$products" ]; then
    mkdir -p "$products"
    keep "$library" "$products/libnook_app_ffi.a"
fi
