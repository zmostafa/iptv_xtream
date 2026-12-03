# IPTV XTREAM

IPTV player for Xtream Codes providers, written in Rust with a [Slint](https://slint.dev) UI.

- Discover page with a spotlight banner and carousels, Live TV / Movies / Series browsing with
  category lists that open instantly even with tens of thousands of titles
- Movie and series pages that merge what the provider sends with free metadata (Cinemeta,
  TVmaze, Wikidata; no API keys): plot, cast, genres, episode titles, plots and thumbnails
- Arabic and other right-to-left text, and search that ignores diacritics, hamza and
  taa-marbuta variants
- Video plays inside the window (libmpv), or in an external `mpv` if you prefer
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

### Where data is stored

| Platform | Folder |
| --- | --- |
| macOS | `~/Library/Application Support/xtream` |
| Linux | `~/.local/share/xtream` |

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
- [ ] Android build (Slint's Android backend; the HTTP client and player need mobile replacements)
- [ ] iOS build

The egui version is kept on branch `dev/v1.3`.

### ⚠️ Warning

This application does not provide content or TV channels, it is a player application which streams from IPTV providers.
