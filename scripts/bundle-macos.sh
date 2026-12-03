#!/usr/bin/env bash
# Builds a release binary and wraps it in dist/Xtream.app, so Finder and the Dock show the app icon.
# The app links libmpv from Homebrew, so it runs on this Mac (install libmpv for other Macs).
set -euo pipefail

cd "$(dirname "$0")/.."
APP="dist/Xtream.app"

cargo build --release

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/xtream "$APP/Contents/MacOS/xtream"
cp packaging/macos/Info.plist "$APP/Contents/Info.plist"
cp assets/icon/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"

# Ad-hoc signature: enough for this Mac to run the app without a developer account.
codesign --force --sign - "$APP"

echo "Built $APP"
echo "Open it with: open $APP"
