#!/usr/bin/env bash
# Regenerates every app icon format from the master SVG.
# Needs: rsvg-convert (brew install librsvg), iconutil (Xcode CLT), python3 with Pillow.
set -euo pipefail

cd "$(dirname "$0")/../assets/icon"
SVG=app-icon.svg

# PNG sizes used by the app and the iOS asset catalog.
rsvg-convert -w 512 -h 512 "$SVG" -o app-icon-512.png
rsvg-convert -w 1024 -h 1024 "$SVG" -o app-icon-1024.png

# macOS .icns, rendered from the SVG at each size (not scaled from one bitmap).
ICONSET=$(mktemp -d)/AppIcon.iconset
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
  rsvg-convert -w "$size" -h "$size" "$SVG" -o "$ICONSET/icon_${size}x${size}.png"
  double=$((size * 2))
  rsvg-convert -w "$double" -h "$double" "$SVG" -o "$ICONSET/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$ICONSET" -o AppIcon.icns

# Windows .ico with the common sizes embedded.
python3 - <<'EOF'
from PIL import Image
Image.open("app-icon-1024.png").save(
    "app-icon.ico", sizes=[(16, 16), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)]
)
EOF

# iOS: a flattened, full-bleed 1024 px icon in an asset catalog (Xcode adds the rounded mask).
IOS_SET=../../packaging/ios/Assets.xcassets/AppIcon.appiconset
mkdir -p "$IOS_SET"
rsvg-convert -w 1024 -h 1024 app-icon-ios.svg -o "$IOS_SET/app-icon-ios-1024.png"
python3 - "$IOS_SET/app-icon-ios-1024.png" <<'EOF'
import sys
from PIL import Image
# App Store icons must be opaque, so drop the alpha channel.
Image.open(sys.argv[1]).convert("RGB").save(sys.argv[1])
EOF
cat > "$IOS_SET/Contents.json" <<'EOF'
{
  "images" : [
    {
      "filename" : "app-icon-ios-1024.png",
      "idiom" : "universal",
      "platform" : "ios",
      "size" : "1024x1024"
    }
  ],
  "info" : {
    "author" : "xcode",
    "version" : 1
  }
}
EOF
cat > "$(dirname "$IOS_SET")/Contents.json" <<'EOF'
{
  "info" : {
    "author" : "xcode",
    "version" : 1
  }
}
EOF

# Android: launcher icons (all densities) and the Android TV home-screen banner.
ANDROID_RES=../../packaging/android/app/src/main/res
for entry in mdpi:48 hdpi:72 xhdpi:96 xxhdpi:144 xxxhdpi:192; do
  density="${entry%%:*}"
  px="${entry##*:}"
  mkdir -p "$ANDROID_RES/mipmap-$density"
  rsvg-convert -w "$px" -h "$px" "$SVG" -o "$ANDROID_RES/mipmap-$density/ic_launcher.png"
done
mkdir -p "$ANDROID_RES/drawable-xhdpi" "$ANDROID_RES/drawable-xxhdpi"
rsvg-convert -w 320 -h 180 tv-banner.svg -o "$ANDROID_RES/drawable-xhdpi/tv_banner.png"
rsvg-convert -w 640 -h 360 tv-banner.svg -o "$ANDROID_RES/drawable-xxhdpi/tv_banner.png"

echo "Icons written to assets/icon, packaging/ios and packaging/android"
