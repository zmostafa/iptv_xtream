# Making money from Xtream

## Model: free player, paid Pro

Everything the app does today stays free: login, live TV, movies, series, search, my list,
downloads, Stremio addons and the player. A free app that works well is what gets installs,
reviews and word of mouth. Pro adds things that matter once people rely on the app every day
(more devices, more accounts, family use, comfort), not things that hold the basics hostage.

No ads. Ads in a video player pay little, hurt reviews, and drag in tracking SDKs, which would
cancel the "no telemetry" promise below.

### Prices (starting point)

| Plan | Price | Why |
| --- | --- | --- |
| Pro lifetime | $14.99 | One-time unlock. Most IPTV users dislike subscriptions on top of their provider's. |
| Pro yearly | $4.99 / year | Low entry price; it also funds cloud features later (sync). |
| Trial | 7 days | Store-managed on iOS/Android; a 7-day licence for desktop/APK. |

Similar players sell premium for roughly $5–10 a year or $20–30 lifetime, so these prices
undercut them while the app is new. Raise lifetime once there are reviews. Run launch discounts
on Gumroad/Lemon Squeezy rather than in the stores.

## Where it's sold

| Platform | How users pay | Notes |
| --- | --- | --- |
| iOS / iPadOS (App Store) | StoreKit in-app purchase | Apple guideline 3.1.1: unlocking features must go through IAP. App Store builds must hide licence-key entry. Apple takes 15% (Small Business Program). |
| Android (Google Play) | Play Billing | Same rule for digital features. 15% on the first $1M a year. |
| Android sideload / Shield APK | Licence key | Sold on Gumroad or Lemon Squeezy (they handle VAT). Sideloading matters for Android TV boxes. |
| macOS / Linux | Licence key | Same store page as the APK. Notarised `.app`, AppImage/`.deb`. |
| iOS sideload (AltStore) | Licence key | AltStore PAL in the EU allows other payment methods. |

All of these unlock the same `Entitlements` in the app (`src/pro/mod.rs`). A store purchase
becomes one more licence source next to keys, so features check `allows(Feature::…)` and never
care where Pro came from.

### Licence keys (built)

- A key is `XTR1.<payload>.<signature>`: the payload is JSON (id, name, plan, issue date,
  expiry), signed with Ed25519. The app holds only the public key and checks keys offline, so
  there's no licence server to run, pay for, or have go down, and nothing to reverse-engineer
  into a key generator.
- Keys are issued with `cargo run --bin xtream-license -- issue <signing key> "<name>" [days]`.
  The signing key lives outside the repo (`~/.config/xtream-license/signing.key`). Back it up
  somewhere safe and never commit it: anyone who has it can make keys, and losing it means old
  keys can't be reissued under the same public key.
- Leaked keys go in `REVOKED` (`src/pro/license.rs`) in the next release.
- Later, a Gumroad/Lemon Squeezy webhook (a small serverless function holding the signing key)
  can email keys automatically after a purchase.

## Risks and how to handle them

- **Store removal.** Apple and Google remove IPTV apps after copyright complaints, almost always
  because an app ships or points to channel lists. Stay a generic player: no bundled playlists,
  no provider partnerships, no channel names in screenshots or store listings, and the "does
  not provide content" warning visible in the app and the listing. Keep the direct-sale channels
  (licence keys) alive, so a store removal doesn't end the income.
- **Piracy of Pro.** Offline keys can be shared. Revocation plus keys that carry the buyer's name
  keeps casual sharing down; don't spend effort on DRM beyond that.
- **Payment disputes and VAT.** Use a merchant of record (Gumroad, Lemon Squeezy, Paddle) for
  direct sales rather than taking payments yourself.

## The Rust edge (use it in the listing)

- **Private by design:** no accounts, no analytics, no ads. Everything stays on the device.
- **Your password stays yours:** credentials never appear in error messages, logs or crash
  reports (tested); encrypted backups use Argon2id and XChaCha20-Poly1305.
- **Memory-safe:** panel responses are parsed in safe Rust. A malicious or broken panel can't
  crash the player into running code.
- **Fast and light:** a native binary with no web view. It starts quickly and handles catalogues
  of 40,000+ movies on an iPad, an old laptop or a Shield.
- **Kind to providers:** throttled requests and backoff mean users don't get their account
  banned by their panel's flood protection, which is a common complaint about other players.

## Pro roadmap

Built:

- [x] Entitlements, offline signed licences, licence tool
- [x] Encrypted backup and restore (account, addons, favourites, watch history), visible in the
      iOS Files app

Next, in order of what people pay for:

1. [x] **Multiple accounts / profiles** (several providers or family members, each with their
       own favourites and history)
2. [x] **TV guide (EPG) and catch-up**: `xmltv.php` and `get_simple_data_table`, a grid guide,
       reminders, archive playback
3. [x] **Parental PIN**: lock categories and adult content, with the PIN stored as an Argon2 hash
4. [x] **Continue watching across devices**: resume points, favourites and history in an
       encrypted sync file in a shared folder (iCloud Drive, Dropbox…), merged per key by
       newest change
5. [x] **Credentials in the OS keychain** on macOS and iOS instead of the app database; free
       for everyone, used in marketing. Still to do: Secret Service on Linux, Keystore on Android
6. [x] **Multi-view**: two to four favourite live channels at once on iPad and desktop
       (limited to the account's connections; tap a tile for its sound)
7. [x] **Themes and layout options**: six accent colours, three poster sizes
8. [x] **Scheduled downloads**: the next 1–3 episodes of series in My list, checked after
       opening the app at most every six hours (still to do: Wi-Fi only, overnight)
9. [x] **Recording live channels** to the downloads folder: from the TV guide, for 30 min,
   1 h, 2 h or until the live programme ends; reconnects when the stream drops, stopping
   early keeps what was recorded (still to do: recordings scheduled for later programmes)

Store work:

- [ ] Store builds without the `full` feature (personal builds have every Pro feature):
      desktop `--no-default-features --features embedded-player`, iOS `XTREAM_STORE_BUILD=1`
- [ ] StoreKit 2 purchase source on iOS (product IDs `pro.lifetime`, `pro.yearly`), restore
      purchases; hide licence entry in App Store builds (a `store` Cargo feature)
- [ ] Play Billing purchase source on Android
- [ ] Backup file picker / share sheet (AirDrop a backup to a new iPad)
- [ ] Store pages: screenshots of the UI with generic content only, privacy "Data Not Collected"
