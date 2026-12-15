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
# Slint's Android build script picks the platform from these; pin them to the SDK installed above.
export ANDROID_PLATFORM="${ANDROID_PLATFORM:-35}"
export ANDROID_BUILD_TOOLS_VERSION="${ANDROID_BUILD_TOOLS_VERSION:-36.0.0}"
# android-build (used by Slint's Android build script) looks up android.jar from the SDK; point it at the exact file.
export ANDROID_JAR="${ANDROID_JAR:-$ANDROID_HOME/platforms/android-$ANDROID_PLATFORM/android.jar}"
[ -f "$ANDROID_JAR" ] || { echo "Missing $ANDROID_JAR: install platform android-$ANDROID_PLATFORM with sdkmanager"; exit 1; }
command -v cargo-ndk >/dev/null || { echo "Install cargo-ndk: cargo install cargo-ndk"; exit 1; }
[ -x "$ANDROID_DIR/gradlew" ] || { echo "Create the Gradle wrapper: (cd packaging/android && gradle wrapper --gradle-version 8.11.1)"; exit 1; }

PROFILE_FLAG=""
GRADLE_TASK="assembleDebug"
if [ "$PROFILE" = "release" ]; then
    PROFILE_FLAG="--release"
    GRADLE_TASK="assembleRelease"
fi

# Personal builds include every Pro feature, like the other platforms (see packaging/ios/build-rust.sh).
# The video is libmpv (the desktop engine), drawn into Slint's GL texture like on desktop.
FEATURES="--features full,embedded-player"
if [ "${XTREAM_STORE_BUILD:-0}" = "1" ]; then
    FEATURES="--features embedded-player"
fi

# libmpv for Android: the libmpv-android build published on Maven Central (GPLv3, same engine as the desktop).
# The AAR carries libmpv.so, FFmpeg, and libc++; they're copied next to libxtream.so so Gradle packages them,
# and the linker finds libmpv.so in the same folder.
LIBMPV_VERSION="1.1.0"
LIBMPV_SHA1="b6a257dc791e1ab284db42f301ca1c6dbda79d74"
LIBMPV_DIR="$ROOT/target/android-libmpv/$LIBMPV_VERSION"
if [ ! -f "$LIBMPV_DIR/jni/arm64-v8a/libmpv.so" ]; then
    echo "==> Downloading libmpv $LIBMPV_VERSION"
    mkdir -p "$LIBMPV_DIR"
    AAR="$LIBMPV_DIR/libmpv-$LIBMPV_VERSION.aar"
    curl -fsSL -o "$AAR" "https://repo1.maven.org/maven2/dev/jdtech/mpv/libmpv/$LIBMPV_VERSION/libmpv-$LIBMPV_VERSION.aar"
    echo "$LIBMPV_SHA1  $AAR" | shasum -a 1 -c - >/dev/null || { echo "libmpv checksum mismatch: $AAR"; exit 1; }
    unzip -q -o "$AAR" 'jni/arm64-v8a/*' -d "$LIBMPV_DIR"
fi
mkdir -p "$JNI_DIR/arm64-v8a"
cp "$LIBMPV_DIR"/jni/arm64-v8a/*.so "$JNI_DIR/arm64-v8a/"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-L native=$JNI_DIR/arm64-v8a ${CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS:-}"

cd "$ROOT"
# Debug sections make libxtream.so ~560 MB, too big to copy to a TV. Stripping only those keeps the
# symbol table, so crash reports still name the functions.
export CARGO_PROFILE_DEV_STRIP="${CARGO_PROFILE_DEV_STRIP:-debuginfo}"
echo "==> Rust core (arm64-v8a, $PROFILE)"
# A shared library for NativeActivity; the desktop binary is not built.
cargo ndk -t arm64-v8a -o "$JNI_DIR" rustc --lib --crate-type cdylib \
    --no-default-features $FEATURES $PROFILE_FLAG

echo "==> Gradle ($GRADLE_TASK)"
APK_SRC="$ANDROID_DIR/app/build/outputs/apk/$PROFILE/app-$PROFILE.apk"
# Gradle rewrites an existing APK in place and can leave the previous library's bytes behind (the file
# then stays at its old size). Start from a fresh archive.
rm -f "$APK_SRC"
(cd "$ANDROID_DIR" && ./gradlew "$GRADLE_TASK")

APK_NAME="xtream-android-$PROFILE.apk"
mkdir -p "$ROOT/dist"
cp "$APK_SRC" "$ROOT/dist/$APK_NAME"
echo "==> Done: dist/$APK_NAME"
