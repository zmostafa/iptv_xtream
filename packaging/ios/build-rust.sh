#!/bin/bash
# Builds the Rust core as a static library for the device. Xcode runs this before every build
# (see project.yml). Uses rustup's cargo: the Homebrew cargo has no iOS standard library.
set -euo pipefail

# Xcode's PATH finds Homebrew's rustc first, and it has no iOS standard library. Pin rustup's.
export PATH="$HOME/.cargo/bin:$PATH"
export RUSTC="$("$HOME/.cargo/bin/rustup" which rustc)"
CARGO="$HOME/.cargo/bin/cargo"
ROOT="$SRCROOT/../.."
TARGET="aarch64-apple-ios"
PROFILE_FLAG=""
if [ "${RUST_PROFILE:-debug}" = "release" ]; then
    PROFILE_FLAG="--release"
fi

if [ "${PLATFORM_NAME:-iphoneos}" != "iphoneos" ]; then
    echo "error: build-rust.sh only builds for iPhone/iPad devices for now (PLATFORM_NAME=$PLATFORM_NAME)" >&2
    exit 1
fi

cd "$ROOT"
# The static library is linked by the app. Only the library is built (not the desktop binary).
# $PROJECT_TEMP_DIR/rust/<target>/<profile>/libxtream.a is where project.yml looks for it.
"$CARGO" rustc --lib --crate-type staticlib --target "$TARGET" --no-default-features \
    $PROFILE_FLAG --target-dir "$PROJECT_TEMP_DIR/rust"
