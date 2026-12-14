#!/bin/bash
# Builds the Android APK for the Shield (arm64): the Rust core as libxtream.so, then the Gradle project.
# Output: dist/xtream-android-<profile>.apk at the repository root.
#
# Needs: ANDROID_HOME and ANDROID_NDK_HOME set, cargo-ndk installed, the aarch64-linux-android Rust
# target, and a Gradle wrapper in packaging/android (see the setup commands).
set -euo pipefail

# Homebrew's cargo has no Android standard library and cargo-ndk calls `cargo` from PATH. Use rustup's.
export PATH="$HOME/.cargo/bin:$PATH"

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
ANDROID_DIR="$ROOT/packaging/android"
JNI_DIR="$ANDROID_DIR/app/src/main/jniLibs"
PROFILE="${PROFILE:-debug}"

: "${ANDROID_HOME:?Set ANDROID_HOME to your Android SDK folder}"
: "${ANDROID_NDK_HOME:?Set ANDROID_NDK_HOME to your NDK folder}"
command -v cargo-ndk >/dev/null || { echo "Install cargo-ndk: cargo install cargo-ndk"; exit 1; }
[ -x "$ANDROID_DIR/gradlew" ] || { echo "Create the Gradle wrapper: (cd packaging/android && gradle wrapper --gradle-version 8.11.1)"; exit 1; }

PROFILE_FLAG=""
GRADLE_TASK="assembleDebug"
if [ "$PROFILE" = "release" ]; then
    PROFILE_FLAG="--release"
    GRADLE_TASK="assembleRelease"
fi

# Personal builds include every Pro feature, like the other platforms (see packaging/ios/build-rust.sh).
FEATURES="--features full"
if [ "${XTREAM_STORE_BUILD:-0}" = "1" ]; then
    FEATURES=""
fi

cd "$ROOT"
echo "==> Rust core (arm64-v8a, $PROFILE)"
# A shared library for NativeActivity; the desktop binary and the desktop libmpv player are not built.
cargo ndk -t arm64-v8a -o "$JNI_DIR" rustc --lib --crate-type cdylib \
    --no-default-features $FEATURES $PROFILE_FLAG

echo "==> Gradle ($GRADLE_TASK)"
(cd "$ANDROID_DIR" && ./gradlew "$GRADLE_TASK")

APK_NAME="xtream-android-$PROFILE.apk"
APK_SRC="$ANDROID_DIR/app/build/outputs/apk/$PROFILE/app-$PROFILE.apk"
mkdir -p "$ROOT/dist"
cp "$APK_SRC" "$ROOT/dist/$APK_NAME"
echo "==> Done: dist/$APK_NAME"
