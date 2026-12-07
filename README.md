# IPTV XTREAM

IPTV player for Xtream Codes providers, written in Rust with a [Slint](https://slint.dev) UI.

- Discover page with a spotlight banner and carousels, Live TV / Movies / Series browsing with
  category lists that open instantly even with tens of thousands of titles
- Movie and series pages that merge what the provider sends with free metadata (Cinemeta,
  TVmaze, Wikidata; no API keys): plot, cast with photos, genres, episode titles, plots and
  thumbnails, and a real landscape backdrop when the provider only has the poster
- Images are cached resized for the screen, in at most 300 MB; the least recently used go first
- Arabic and other right-to-left text, and search that ignores diacritics, hamza and
  taa-marbuta variants
- Video plays inside the window (libmpv), or in an external `mpv` if you prefer; on iPad and
  iPhone it plays in a full-screen VLC player (MobileVLCKit)
- Downloads with resume for offline viewing; the catalogue and artwork are cached too
- Stremio addons: browse their catalogs, and stream through a debrid service with addons such as
  Torrentio

### ⚡ Notification

I am building this app for fun and also for my Rust learning journey; consider it a PoC project.

### Building (desktop)

Requires Rust 1.95 or newer (Slint's minimum).

The embedded player links against **libmpv**:

| Platform | Install |
| --- | --- |
| macOS | `brew install mpv` |
| Debian / Ubuntu | `sudo apt install libmpv-dev` |
| Fedora | `sudo dnf install mpv-libs-devel` |
| Arch | `sudo pacman -S mpv` |

```sh
cargo run --release
```

If libmpv lives somewhere unusual, point the build at it with `MPV_LIB_DIR=/path/to/lib`.

Without libmpv, build with `cargo run --release --no-default-features`: streams then open in
an external `mpv` (it must be on your `PATH`). You can also choose the external player in
Settings.

Linux also needs the usual windowing and font packages (Debian/Ubuntu:
`sudo apt install pkg-config libssl-dev libfontconfig-dev libxkbcommon-dev libwayland-dev`).

### Distributing (desktop)

**macOS**: build an app bundle with the icon, so it shows up properly in Finder and the Dock:

```sh
./scripts/bundle-macos.sh                                   # → dist/Xtream.app
ditto -c -k --keepParent dist/Xtream.app dist/Xtream-macos.zip   # to share it
```

The bundle is ad-hoc signed and links Homebrew's libmpv, so the Mac that runs it needs
`brew install mpv`. Since it isn't notarized, the first start on another Mac needs right-click →
**Open** (or `xattr -dr com.apple.quarantine Xtream.app`).

**Linux**: `cargo build --release` and ship `target/release/xtream`; the machine running it needs
libmpv (`libmpv2` on Debian/Ubuntu, `mpv-libs` on Fedora, `mpv` on Arch).

### Building (iPad / iPhone)

Requires a Mac with Xcode, and:

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
brew install xcodegen
./scripts/fetch-vlckit.sh     # MobileVLCKit (~1 GB unpacked) into packaging/ios/Frameworks
```

In `packaging/ios/project.yml`, set `DEVELOPMENT_TEAM` to your own team ID (Xcode → Settings →
Accounts → your Apple ID; a free Apple ID works) and give `PRODUCT_BUNDLE_IDENTIFIER` a name of your
own (bundle IDs are unique per Apple account). Then generate the project:

```sh
cd packaging/ios && xcodegen generate
open Xtream.xcodeproj
```

Pick your device or a simulator and press Run. Xcode's build step compiles the Rust core
(`build-rust.sh`) into a static library. The first time on a device you also need to:

- turn on **Settings → Privacy & Security → Developer Mode** on the iPad/iPhone, and
- trust your certificate under **Settings → General → VPN & Device Management**.

The same from the command line (the device ID is in `xcrun devicectl list devices`):

```sh
xcodebuild -project Xtream.xcodeproj -scheme Xtream -sdk iphoneos -configuration Release \
  -destination "platform=iOS,id=<device id>" -allowProvisioningUpdates build
xcrun devicectl device install app --device <device id> \
  ~/Library/Developer/Xcode/DerivedData/Xtream-*/Build/Products/Release-iphoneos/Xtream.app
```

The app is landscape only. With a free Apple ID, apps installed this way stop opening after
7 days; run it from Xcode again, or use AltStore (below), to renew.

### Distributing (iPad / iPhone) with AltStore

[AltStore](https://altstore.io) installs an `.ipa` with your own Apple ID and re-signs it every
7 days in the background, so it works without a paid developer account. Build an unsigned `.ipa`:

```sh
cd packaging/ios
xcodebuild -project Xtream.xcodeproj -scheme Xtream -configuration Release -sdk iphoneos \
  -derivedDataPath build CODE_SIGNING_ALLOWED=NO build
rm -rf Payload && mkdir Payload
cp -R build/Build/Products/Release-iphoneos/Xtream.app Payload/
zip -qry Xtream.ipa Payload
```

Copy `Xtream.ipa` to the device (AirDrop, Files) and open it in AltStore (**My Apps → +**).
AltStore needs AltServer running on a computer on the same Wi-Fi to refresh the app.

MobileVLCKit is LGPL v2.1: it ships as a separate dynamic framework inside the app, so it can be
replaced; anyone you share the `.ipa` with is entitled to VLCKit's source
([code.videolan.org/videolan/VLCKit](https://code.videolan.org/videolan/VLCKit)).

### Where data is stored

| Platform | Folder |
| --- | --- |
| macOS | `~/Library/Application Support/xtream` |
| Linux | `~/.local/share/xtream` |
| iOS | the app's private `Library/Application Support/xtream` (removed with the app) |

It holds the database (`db`), the artwork cache, downloads and the player's resume positions.
Set `XTREAM_DATA_DIR` to use another folder. A `./iptv_cache` folder from older versions is
moved there on the first start.

### Stremio and debrid streaming

Cinemeta (Stremio's catalog of popular movies and series) is built in. To stream from them:

1. Open [Torrentio's configure page](https://torrentio.strem.fun/configure), choose your debrid
   service (Real-Debrid, AllDebrid, Premiumize, TorBox…) and enter its API key.
2. Copy the generated manifest URL (the "Copy link" button, or the `stremio://` link).
3. In the app, open **Settings → Stremio addons**, paste it and press **Add**.

Movie and episode pages then show a **Sources** button listing the streams. The manifest URL
contains your debrid key; it is stored only in the local database and never logged. Torrent-only
results (without a debrid link) are listed but can't be played. More addons:
[stremio-addons.net](https://stremio-addons.net).

### Being kind to the provider

Panels ban accounts that send too many requests (HTTP 469). The app sends one request at a time,
at least a second apart, stops for five minutes when the panel pushes back, refreshes the
catalogue only when you ask (or on first login), downloads one file at a time, and waits longer
between each attempt to reopen a dropped live channel.

### Development

```sh
cargo test                       # parsing tests against real (sanitized) panel responses
XTREAM_DUMP_DIR=dump cargo test full_catalogue -- --ignored   # same checks over a full dump
```

Debug builds read a few environment variables to open a page and take a screenshot without
clicking through: `XTREAM_OPEN` (`movies`, `series:<category>:<id>`, `search:<text>`, …),
`XTREAM_SCREENSHOT=out.png` and `XTREAM_SCREENSHOT_AFTER=<seconds>`. See `src/ui/debug.rs`.

### Roadmap

- [x] Xtream client that panels don't ban: one request at a time, spacing, five-minute cooldown on
      HTTP 469/429/503
- [x] Parse what panels really send (numbers as strings, nulls, `[]` for objects, both key spellings),
      tested against real responses; placeholders ("0", "null", "N/A") never reach the UI
- [x] Shared core library + Slint 1.19 app
- [x] UI modeled on [Series Troxide](https://github.com/MaarifaMaarifa/series-troxide): discover page
      with carousels, show/movie pages with banner and metadata, seasons and episodes with watched
      tracking, my list, settings
- [x] Free metadata without API keys: Cinemeta, TVmaze, Wikidata (`tmdb_id` → IMDb id); cached offline
- [x] Embedded player (libmpv rendering into an OpenGL texture), external mpv as fallback
- [x] RTL/Arabic text and Arabic-aware search
- [x] Downloads page: queue, progress, resume, delete; browsing from the local cache
- [x] Stremio addons: catalogs, debrid streams played in the app
- [x] Platform data folder, migrating the old `./iptv_cache`
- [x] iOS / iPadOS build: Xcode project generated by xcodegen, Skia on Metal, VLC player,
      installable with a free Apple ID or AltStore
- [ ] Android build:
  - [ ] Slint's Android backend (`android-activity`), built with `cargo-apk` or `xbuild`
  - [ ] Video player: libVLC for Android (same approach as iOS: a native full-screen player
        behind `src/player/native.rs`), or hand the stream to an installed player with an intent
  - [ ] TLS: reqwest's `native-tls` needs OpenSSL on Android; switch that target to `rustls`
  - [ ] Data folder from the app's internal storage, downloads into app-specific external storage
  - [ ] Landscape-only activity, launcher icon from `assets/icon`
  - [ ] Signed `.apk` for sideloading
- [ ] Mark the next episodes as watched when the iOS player moves through a season; resume
      position in the iOS player
- [x] Xtream Pro: offline signed licences, encrypted backup and restore
- [ ] Pro features and store purchases: see [docs/MONETIZATION.md](docs/MONETIZATION.md)

### Xtream Pro and licences

Provider passwords are kept in the Keychain on macOS and iOS, not in the app's database (debug
desktop builds only use it with `XTREAM_KEYCHAIN=1`, since macOS asks again for every new
build).

Everything above is free. Pro (Settings → Xtream Pro) adds:

- **Encrypted backups**: one file with the account, addons, favourites and watch history,
  sealed with a passphrase (Argon2id + XChaCha20-Poly1305). Backups go to
  `~/Documents/Xtream Backups` on desktop and to Files › On My iPad › Xtream › Backups on iOS.
- **Profiles**: several provider accounts, each with its own favourites and history.
- **TV guide and catch-up**: a channel's programmes by day; past ones play from the archive.
- **Parental lock**: a PIN (stored as an Argon2 hash) that hides adult categories and any
  categories whose name contains words you choose.
- **Sync across devices**: favourites, watched marks, history and resume points travel in an
  encrypted file in a folder all your devices reach (iCloud Drive, Dropbox, a network share).
  Every device uses the same sync passphrase; the newest change to each item wins.
- **Multi-view**: two to four favourite channels side by side (up to the number of connections
  your provider allows). Tap a tile for its sound; on iPad, double-tap to zoom it.
- **Appearance**: accent colours and poster sizes.
- **Automatic downloads**: the next episodes of the series in My list download by themselves,
  ready offline.
- **Recording live TV**: Record in a channel's TV guide saves it to Downloads for 30 minutes,
  one or two hours, or until the current programme ends. A recording uses one of your
  provider's connections while it runs; stopping it early keeps what was recorded.

Licence keys are Ed25519-signed and checked offline against the public key in
`src/pro/license.rs`. To issue them:

```sh
cargo run --bin xtream-license -- keygen ~/.config/xtream-license/signing.key  # once; back it up, never commit it
cargo run --bin xtream-license -- issue ~/.config/xtream-license/signing.key "Buyer Name"      # lifetime
cargo run --bin xtream-license -- issue ~/.config/xtream-license/signing.key "Buyer Name" 365  # one year
```

`keygen` prints the public key to paste into `PUBLIC_KEY`. In debug builds, `XTREAM_PRO=1`
unlocks Pro without a key.

The egui version is kept on branch `dev/v1.3`.

### ⚠️ Warning

This application does not provide content or TV channels, it is a player application which streams from IPTV providers.
