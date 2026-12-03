# IPTV XTREAM

IPTV Player with support for xtream APIs written in Rust.
### ⚡ Notification

I am building this app for fun and also for my Rust learning journy, and I do not have the experience to design a nice UX, later also will be a huge refactoring as now I consider it a PoC project.

#### Building app with  `egui`

To build the `egui` version, you need to checkout branch `dev/v1.2` then run `cargo run --release` 

#### Building app with  `slint` 

To build the `egui` version, you need to checkout branch `dev/vSlint` then run `cargo run --release` 

##### Dependancies

The app uses `mpv` player for playing the streams, also uses `wget` for downloading the content for offline playing.
Make sure you install both applications before using the IPTV Player.


### Roadmap

One UI for every platform: **Slint** (native bidi/RTL text, official Android and iOS support,
retained-mode rendering that only redraws what changed). The egui build on `dev/v1.3` stays as a
working desktop version while the Slint app catches up.

- [x] Xtream client that panels don't ban: one request at a time, spacing, backoff on HTTP 469/429
- [x] Parse what panels really send (numbers as strings, nulls, `[]` for objects, both key spellings),
      tested against real responses; placeholders ("0", "null", "N/A") never reach the UI
- [x] Fetch content only when required, cached; big categories open instantly (virtualized lists)
- [x] Fix series loading (no more blocking fetch on every frame)
- [x] Movie/series plot and info (`get_vod_info` / `get_series_info`)
- [x] Embedded player (libmpv) in egui, external mpv as fallback
- [x] RTL/Arabic text in egui (custom bidi layer)
- [x] Search (Arabic-aware: ignores diacritics, hamza and taa-marbuta variants) and favorites
- [x] Downloads without wget
- [ ] Shared core library + Slint app (desktop)
- [ ] UI modeled on [Series Troxide](https://github.com/MaarifaMaarifa/series-troxide): discover page
      with carousels, show/movie pages with banner and metadata, seasons and episodes with watched
      tracking, my list, settings
- [ ] Free metadata without API keys: Cinemeta (movies and series), TVmaze (series and episodes),
      Wikidata to map the panel's `tmdb_id` to an IMDb id; cached for offline use
- [ ] Embedded player in Slint (libmpv rendering into an OpenGL texture)
- [ ] Offline: downloads page (queue, progress, resume, delete) and browsing from the local cache
- [ ] Stremio addons: add addon URLs, browse their catalogs, play their HTTP streams in the app
- [ ] Store data in the platform's data folder instead of `./iptv_cache` (migrating the old cache)
- [ ] Android build
- [ ] iOS build

### ⚠️ Warning

This application does not provide content or TV channels, it is a player application which streams from IPTV providers.