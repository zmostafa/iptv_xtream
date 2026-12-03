#!/usr/bin/env bash
# Downloads MobileVLCKit (the iOS video player) into packaging/ios/Frameworks.
# The framework is large, so it is not committed. The URL and checksum come from the
# CocoaPods spec for MobileVLCKit 3.7.5 (LGPL v2.1).
set -euo pipefail

VERSION=3.7.5
URL=https://download.videolan.org/pub/cocoapods/prod/MobileVLCKit-3.7.5-a213fd11-6de05adc.tar.xz
SHA256=a76f7a6cfcde4209b56f943e6e18400659d8a7a93ff482f8b1d059468d11e6be

cd "$(dirname "$0")/../packaging/ios"
DEST=Frameworks

if [ -d "$DEST/MobileVLCKit.xcframework" ]; then
    echo "MobileVLCKit $VERSION is already in packaging/ios/$DEST"
    exit 0
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

echo "Downloading MobileVLCKit $VERSION ..."
curl -fL --progress-bar "$URL" -o "$TMP/mobilevlckit.tar.xz"
echo "$SHA256  $TMP/mobilevlckit.tar.xz" | shasum -a 256 -c -

tar -xJf "$TMP/mobilevlckit.tar.xz" -C "$TMP"
FRAMEWORK=$(find "$TMP" -maxdepth 3 -name "MobileVLCKit.xcframework" -type d | head -1)
if [ -z "$FRAMEWORK" ]; then
    echo "error: MobileVLCKit.xcframework not found in the download" >&2
    exit 1
fi

mkdir -p "$DEST"
mv "$FRAMEWORK" "$DEST/"
echo "Installed packaging/ios/$DEST/MobileVLCKit.xcframework"
