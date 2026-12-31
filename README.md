<div align="center">
<img height="120" src="assets/polaris/icon.png" alt="Polaris Player" />

<h3 style="font-size: 30px">Polaris Player </h3>

A modern YouTube Music player built in Rust with [GPUI](https://gpui.rs), Zed's GPU-accelerated UI framework.
<br><small>GPL-3.0-or-later · rebranded from Mixtapes</small>

</div>

[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg)](LICENSE)
[![CI](https://github.com/prism-shader/polaris-player/actions/workflows/ci.yml/badge.svg)](https://github.com/prism-shader/polaris-player/actions/workflows/ci.yml)

> [!NOTE]
> Polaris Player is a GPL-3.0-or-later rebrand of [Mixtapes](https://github.com/m-obeid/Mixtapes) with the user interface fully rewritten on GPUI.
> The Polaris name, star logo and emerald palette come from the Polaris desktop app in the Polaris organization.
> Not affiliated with YouTube or Google.

---

## Features

- **YouTube Music** — library, playlists, liked songs, artists, albums, uploads and search
- **Polaris look** — emerald accent, Polaris star icon, light and dark themes, cover-derived accent and blurred backdrop
- **GPUI interface** — GPU-accelerated windows, responsive compact layout, virtual lists, Vim-free keyboard shortcuts
- **Full playback** — queue management, shuffle, repeat, gapless playback, seeking, volume, visualizer and expanded player
- **Synced lyrics** — multiple providers, word timing, translation, romanization and karaoke sweep
- **Downloads** — save tracks for offline playback with tags, covers and playlist mirrors
- **Integrations** — MPRIS, Last.fm/ListenBrainz scrobbling, Discord Rich Presence and desktop media controls
- **Local-first** — playlists, likes and listening history work without signing in
- **Links** — opens YouTube/YouTube Music links and registers the `polaris://` scheme

## Build from source

Linux packages (Debian/Ubuntu names):

```sh
sudo apt-get install build-essential pkg-config cmake ninja-build clang \
  libssl-dev libsqlite3-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libwayland-dev libx11-dev libxcb1-dev libxcb-xkb-dev \
  libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
  libxcb-randr0-dev libxcb-util-dev libxcb-cursor-dev \
  libfontconfig1-dev libfreetype6-dev libvulkan-dev libegl1-mesa-dev libgl1-mesa-dev \
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good
cargo build --release
./target/release/polaris-player
```

CI (`.github/workflows/ci.yml`) runs `cargo check --all-targets`, `cargo test` and a release build, and uploads the Linux binary as `polaris-player-linux-x86_64`.

## Signing in

Polaris Player works without an account: playlists, likes, subscriptions and history are stored locally. To use your YouTube Music library, sign in from **Sign In** in the app. The GPUI dialog accepts pasted browser request headers (including the `SAPISID` cookie), a `headers_auth.json` / `browser.json` file path, or a JSON header map. The “Open Sign-In Page” button opens the Google sign-in page in your system browser.

Data is kept in the same locations as Mixtapes (`~/.local/share/muse` on Linux) so existing settings, downloads and local libraries carry over. Downloads default to `~/Music/Polaris Player`.

## Credits and license

- **Mixtapes** by Mohamad Obeid and contributors — the original GPL-3.0-or-later music player and backend this project is based on: <https://github.com/m-obeid/Mixtapes>
- **Polaris** — name, star logo and emerald theme tokens, from the Polaris desktop app: <https://github.com/Polaris-gg/polaris>
- Polaris Player is distributed under the **GPL-3.0-or-later**. See [LICENSE](LICENSE).
