# Mixtapes UI Rewrite Spec (GPUI)

Scope: complete behavioural specification of the current GTK4/libadwaita UI in `src/ui/**`, and the backend/API surface it depends on, so the whole UI can be rewritten in GPUI while keeping the Rust backend (audio, net, lyrics, downloads, local library, MPRIS, scrobbler, Discord, etc.).

Source of truth: `src/` at branch `gpui` (commit `a50a75d`), `resources/style.css`, `ARCHITECTURE.md`, `CONTEXT.md`.

---

## 1. Runtime architecture & boundaries

- **GTK main thread** owns `Player` (`Rc<Player>`), `PlayerState` (GObject), `Queue` (inside Player), every widget, `UiContext`, `Online`, `Appearance`.
- **Audio thread** (`mixtapes-audio`): owns the GStreamer `playbin`, bus watch, 100 ms position ticker, spectrum; runs its own `glib::MainContext`. Commands in (`AudioCommand`), events out (`AudioEvent` unbounded lossless; `AudioTelemetry` bounded 64, newest-wins). Every event carries a `generation: u64`.
- **tokio runtime** (`mixtapes-net`, 4 workers): `reqwest`, `yt-dlp` subprocesses, disk caches, image/cover effects, lyrics fetch, downloads, uploads. UI calls `NetHandle::spawn(fut) -> JoinHandle` and awaits the handle on the ui executor (`glib::spawn_future_local` today).
- **`App`** (`src/main.rs`): `{ player: Rc<Player>, net: NetHandle, downloads: Arc<Downloads>, download_events: RefCell<Option<Receiver<downloads::Event>>>, paths: Paths, demo: Option<Demo>, window: RefCell<Option<Rc<MainWindow>>>, mpris: RefCell<Option<Rc<Mpris>>>, scrobbler: Arc<Scrobbler>, lyrics: Lyrics, discord: Discord, local: Arc<LocalLibrary> }`.
- **`UiContext`** (`src/ui/context.rs`) is what every page receives: `{ player: Rc<Player>, net: NetHandle, paths: Paths, nav: Rc<Navigator>, online: Rc<Online>, downloads: Arc<Downloads>, lyrics: Lyrics, local: Arc<LocalLibrary>, compact: Cell<bool>, compact_listeners, download_listeners, download_sink }`.
  - `Navigator`: `set_sink(Fn(NavRequest))`, `go(NavRequest)`, `set_library_refresh`, `refresh_library()`, `set_library_card_refresh`, `refresh_library_card(playlist_id)`, `set_upload_picker`, `pick_uploads()`.
  - `NavRequest`: `Playlist{id,title,thumb}`, `Album{id,title,thumb}`, `Artist{id: Option<String>, name}`, `Category{title, params}`, `AllMoods{title, items: Vec<Category>}`, `Search{query}`, `Discography{channel_id, title, browse_id: Option<String>, params: Option<String>, initial: Vec<MediaItem>}`.
  - `UiContext`: `pump_downloads(receiver)`, `set_download_sink(Fn(Vec<Track>, album_title, album_id))`, `download(tracks, album_title, album_id)` (falls back to `downloads.queue_tracks` when no window/sink), `on_download(Fn(&DownloadEvent)->bool)` (false unregisters), `set_compact(bool)`, `on_compact(Fn(bool)->bool)` (called immediately with current value).
- **`PlayerState`** (`src/state/mod.rs`, GObject) is the single UI-facing store on the UI thread; only `Player` writes it. UI must be driven by its properties/signals.
- **`Player`** (`src/player.rs`) executes all playback commands. UI never sends `AudioCommand` or touches the queue model directly.

---

## 2. Screens, data sources, interactions

### 2.1 Window shell (`src/ui/window.rs`)

**Structure**
- `adw::ApplicationWindow` title "Mixtapes", default 1040×700, content = `ToastOverlay` → `BottomSheet` (expanded player sheet) → `OverlaySplitView` (content + queue sidebar `QueuePanel` with class `sidebar`; min sidebar 250, max 450, `show_sidebar=false`, gestures disabled) → `ToolbarView`:
  - top bars: `HeaderBar` then `SearchBar` (entry inside `adw::Clamp` max 600).
  - content: `SheetStack` with browser (`ScrolledWindow` around `adw::ViewStack`) and desktop `DesktopCoverView` (sheet over browser).
  - bottom bars: player bar slot (1 px min-height `Box` holding a `Revealer` with 200 ms SlideUp around `PlayerBar`) and `ViewSwitcherBar`.
- `ViewStack` (non-homogeneous) has 3 tabs; each is an `adw::NavigationView` whose root page is tagged `"root"`:
  - `home` — "Home", icon `user-home-symbolic`, child `HomePage`
  - `library` — "Library", icon `media-optical-symbolic`, child `LibraryPage`
  - `search` — "Explore", icon `compass2-symbolic`, child `ExplorePage` (also hosts search results)
- Header bar:
  - start: back button (`go-previous-symbolic`, hidden unless pushed page or desktop cover view open), search toggle (`system-search-symbolic`, tooltip "Search"), bound bidirectionally to `SearchBar.search-mode-enabled`.
  - title widget: `adw::ViewSwitcher` (wide policy) on desktop, `adw::WindowTitle("Mixtapes", "")` on compact; window title follows pushed page title via `set_on_header_title` (empty → "Mixtapes").
  - end: `LibraryRefresh` button+spinner (visible only when current tab/page supports refresh), Download progress button (pie + popover), Upload progress button (pie + popover), avatar `MenuButton`, primary `MenuButton` (`open-menu-symbolic`).
- Window close handler: if `background_play` (default true) and queue non-empty and `current_index >= 0`, hide window instead of quiting (background playback via tray on Windows, app stays alive).
- App flags: `HANDLES_OPEN`; demo runs use `NON_UNIQUE`. `mixtapes <link>` calls `window.open_link(uri)`.
- Startup: `window.present()`; after 700 ms (non-demo) `welcome_or_release_notes(ctx)`: if `onboarding::pending(ctx)` present onboarding wizard; else if `release_notes::due(ctx)` present release notes.

**Pushed pages / back navigation**
- Every pushed page is an `adw::NavigationPage` stored with `set_data("pushed", PushedPage::{Playlist, Discography, Artist, Category, History, AllMoods})`; pages are pushed on the active tab's `NavigationView` via `push_page` (dismisses desktop cover view, closes search bar, skips if visible page has identical title, wraps child in `style_only_while_shown`).
- `navigate(request)` (`Navigator` sink):
  - `Playlist|Album` → `open_playlist(id, InitialData{title, thumb, author:None})`
  - `Discography` → `open_discography(channel_id, title, browse_id, params, initial)`
  - `Artist` → `open_artist(id, name)`; `id=None` → `resolve_artist_from_player()` (watch playlist channel for current video; opens artist page or toast).
  - `Category` → `open_category(params, title)`; `AllMoods` → `open_all_moods(title, items)` (sets header title to `display_title(title)`).
  - `Search{query}` → opens search bar, sets text, cursor end (trips search flow).
- Back button visible when desktop cover view open OR active tab nav has a previous page (`update_back_button`). Clicking: closes cover view if open; else `nav.pop()`. Title resets to "Mixtapes" when no deeper page.
- Clicking the active tab (ViewSwitcher or ViewSwitcherBar) again pops that tab's nav to tag `"root"` (uses 100 ms delayed check that visible tab did not change).
- Switching tabs: dismisses desktop cover view; clears applied search filter and clears search entry; if search bar is open and new tab isn't `search`, closes search bar.
- Refresh button (`RefreshTarget`): root tab library/home/explore; pushed refreshable user playlist; history. Shows spinner while running (polls playlist `content_spinner_visible()` / history `is_loading()` every 250 ms). Refresh button hidden while a pushed page has no refresh target. Tab switch updates visibility. `Ctrl+R`/F5 triggers it.
- Specific openers:
  - `open_downloads()`: PlaylistPage `prepare_virtual("DOWNLOADS")`, title "Downloaded Songs"; on shown → `show_downloads()`.
  - `open_uploads()`: PlaylistPage `prepare_virtual("UPLOADS")`, title "Uploaded Songs"; on shown fetch `playlists::get_upload_songs(api)` then `show_virtual(title, tracks, "{n} uploaded songs")`.
  - `open_upload_artist(browse_id,name)`: virtual playlist over `uploads::artist_songs(api, browse_id, 200)`.
  - `open_history()`: if signed in and offline → toast "History requires an internet connection"; else push `HistoryPage`, on shown `load()`.
  - `open_own_channel()`: resolved once per session from account handle via `artist::resolve_handle`; opens artist page; failure toast "Couldn't open your channel".
  - `open_link(text)`: if `links::is_youtube_url`; resolves async: `Song` → `player.play_link(video_id, playlist_id)`; `Playlist`/`Album`/`Artist` → navigate; None → toast "Mixtapes cannot open this link"; error → "Could not open the link".
  - `open_artist`: rejects channel ids starting `FEmusic_library_privately_owned` with toast "Uploaded artists are not available yet".
  - `open_playlist` page calls `load_playlist` when nav page shown; `open_discography` / `open_artist` load immediately.
  - `open_category`: creates CategoryPage, pushes, loads immediately. `open_all_moods`: pushes page only.
- `visible_pushed_page`, `active_filterable`, `on_library_root`, `active_filter`:
  - Search bar filters instead of searching on Library root (filters library cards) and on pushed `Playlist`, `Discography`, `AllMoods`, `History` pages (`filter_content`); `Artist` and `Category` are not filterable.
  - `clear_applied_filter()` filters the remembered page with "".
- `refresh_current`: triggers refresh button click if visible.
- `toggle_player` (Ctrl+E): no-op if queue empty; if compact and bottom sheet open → dismiss; else expand.

**Search bar**
- `SearchBar` + `SearchEntry` placeholder "Search...".
- Opening search mode: focuses entry; if active filter exists (Library/playlist/etc.) stays; else switches to `search` tab and pops its nav to root.
- Closing search mode: clears applied filter; `explore.show_explore()`.
- On text change:
  1. cancel debounce timers; `sync_recent_searches()` (show recent popover when search mode on, entry empty, and (no active filter or library root)).
  2. If text is a YouTube URL and `open_link` accepts it: clear entry next idle, close search.
  3. Recent search timer: if no filter or library root and trimmed chars ≥ 3, after **2 s** settle remember query in `recent_searches`.
  4. If active filter: call it immediately with text; store as applied filter when non-empty; return.
  5. Else debounce **600 ms** → `run_search(text)`: empty → `explore.show_explore()`; <3 chars → ignore; else ensure `search` tab, `explore.show_results(text)`.
- `search_entry.stop-search` (Escape): closes search bar, clears applied filter, re-applies filter with "".
- Recent searches: `recent_searches` pref array, max 7; typing a longer phrase starting with an older query replaces the older; repeat moves to top. Popover (non-autohide, under entry) lists queries with search icon, click fills entry, plus "Clear Recent Searches".
- Constants: `SEARCH_DEBOUNCE=600ms`, `RECENT_SETTLE=2s`, `SEARCH_MIN_CHARS=3`, `NETWORK_SETTLE=1500ms`.

**Network state / offline**
- `Online` (`net/online.rs`): optimistic true before first probe; TCP connect to `music.youtube.com:443` on tokio, timeout **5 s**; stale answer re-probes after **15 s**; `force_offline` pref cached **10 s** and forces false (probe skipped); `probe_now(cb)` joins in-flight probe; listeners fire once per real transition on UI thread.
- Window `install_network_state`:
  - subscribes `online.add_listener` → `apply_network_state` on transition.
  - `gio::NetworkMonitor::network_changed` → reset 1.5 s settle timer → `online.invalidate(); online.probe_now(None)`.
  - `timeout_add_seconds(5)` backstop: `probe_now` on every tick while offline, at most every 30 s while online. (Replaced with UI timer in GPUI; no Gio needed.)
- `apply_network_state(online)`:
  - online: toast "Back online"; `cover::retry_failed()`; `library.apply_offline_state()`, `library.load_library(false)`; `explore.load_explore_data(true)`; `home.refresh()`; if not Authenticated spawn `client.validate()`.
  - offline: toast "Offline - downloaded songs still available"; `library.apply_offline_state()`; `explore.load_explore_data(true)`; `home.refresh()`.
- `force_offline_changed()` (from prefs toggle): `online.invalidate(); probe_now(None); player.offline_changed(); library.apply_offline_state(); library.load_library(false); explore.load_explore_data(true); home.refresh()`.
- `check_auth_on_startup`: skipped while onboarding pending. Subscribes auth watch: `Anonymous` + `login_skipped` → stop; `Anonymous|Invalid` → if online show login after 500 ms else toast "No internet - running in offline mode"; `Authenticated` → stop; `Unverified` → wait for watch change.
  - Fresh install pending check: no `onboarding_done`, not `login_skipped`, and auth `Anonymous`. Existing signed-in user is marked done immediately.
- Home / Explore load machines (pages own them):
  - Home: one fetch at a time; offline → status page (icon `network-offline-symbolic`, "You're offline", "Home requires an internet connection.\nYour downloaded songs are still available.", no retry). Other failure: retry up to **2** times with delays `1500*(attempt+1)` ms, then status ("Couldn't load Home", retry button resets retry count). Success resets retry.
  - Explore: offline → inline status block; other failure retried up to **3** times at `1500*(attempt+1)` ms, then "Couldn't load Explore" + Retry.

**Toast / notices**
- `ToastOverlay` top; `add_toast(message)` plain text (`use_markup(false)`).
- `PlayerState` signals wired to toasts: `track-error(video_id,title,message)` → "Couldn't play track: {reason}" or "Couldn't play '{title}': {reason}"; `notice(message)` → toast.
- `ui::toast(widget, msg)` finds nearest `ToastOverlay` ancestor.

**Header progress buttons** (`ProgressButton` in window.rs)
- Circular pie icon drawn in a `DrawingArea` (fraction 0..1) inside flat button; popover (`gtk::Popover`) anchored above/below with a vertical `Box` of queue rows.
- `set_fraction(Some(f))` shows button + updates pie; `None` hides button.
- Download popover rows (`DownloadQueue`): per track: title label, status label ("Queued", "{percent}%", "Done", "Cancelled", "Failed"), progress bar (hidden until Progress), Cancel button (`window-close-symbolic`, calls `downloads.cancel(id)`; hidden after progress/complete). Rows linger 5 s after Idle then clear. `Idle{downloaded>0}` toasts "Downloads complete" and refreshes library. `Queued`/`Advanced` update pie fraction via `downloads.progress()`.
- Upload popover rows (`UploadQueue`): pick files via `FileDialog` multi-open filtered by `net::uploads::SUPPORTED` (`mp3,m4a,wma,flac,ogg`); requires auth else toast "Sign in to upload songs"; one file at a time; rows show filename + status; progress callback updates pie, on completion toast "Uploads complete"; lingering 8 s; library refreshes when drained.

**Drag & drop / gestures**
- Player bar drag-up: `watch_drag` on content box (drag down positive, drag up negative). Desktop: calls `SheetStack::drag(drag, on_sheet=false)` so browser sheet follows pointer; compact: dy < -15 opens sheet (claims gesture). Tap on bar (not on button/slider/menu) toggles expand/collapse. Compact horizontal swipe (|vx|>350, vy small, cooldown 500 ms) → next/previous.
- Desktop cover view: downward drag on cover area drives `SheetStack::drag(drag, true)`; background click (not on controls) dismisses.
- Queue rows: drag handle (`list-drag-handle-symbolic`) `DragSource` carrying index string; drop target on upper/lower half inserts before/after (`player.move_queue_item`), classes `drop-above`/`drop-below`; `DragScroll` auto-scrolls list within 56 px of top/bottom (max 600 px/s) during drag.
- Playlist rows: drag reorder via `TrackRow` (same drop classes, `TrackList::drag_keys`), drag carries selected rows if starting on a selected row.
- macOS two-finger swipe-back: `install_swipe_back` (only if trackpad not reported as touchpad): capture scroll events; 120 px rightward travel with horizontal dominance triggers back if back button visible, skipping when starting over a horizontally scrollable list (`scrolls_sideways_at`). GPUI should implement equivalent trackpad swipe-back.

**Keyboard**
- Window action accelerators (app-level via `set_accels_for_action`; `<Primary>` maps to Cmd/Meta on macOS):
  - `win.preferences`: Ctrl+, 
  - `win.shortcuts`: Ctrl+? and Ctrl+/
  - `win.quit`: Ctrl+Q
  - `win.toggle-player`: Ctrl+E
  - `win.refresh`: F5, Ctrl+R
  - `win.search`: Ctrl+F
  - macOS only: `window.close` Ctrl+W, `window.minimize` Ctrl+M
- Key controller (capture phase):
  - Escape: if search mode → close search & focus window; else if back visible → back; else propagate.
  - If focus is `Text`/`TextView`/`Entry`: ignore other keys.
  - Space or AudioPlay → `player.toggle_play()`; AudioNext → `player.next()`; AudioPrev → `player.previous()`.
  - Printable non-whitespace without Ctrl/Alt/Meta: open search bar, focus entry, insert character.
- Shortcuts dialog lists: General (Preferences Ctrl+,; Keyboard Shortcuts Ctrl+?; Refresh F5/Ctrl+R; Go Back / Close Search Escape; Quit Ctrl+Q; macOS Close Window Ctrl+W, Minimize Ctrl+M), Playback (Play/Pause Space; Open/Close Player Ctrl+E), Search (Search Ctrl+F).

**Sidebar / queue panel behaviour**
- `show_queue(show)`: sets split view sidebar + records `sidebar_explicitly_opened`.
- `toggle_queue`: no-op on compact; toggles sidebar; refuses to open when queue empty.
- `sync_player_bar_visibility`: player bar revealer reveals only when queue non-empty (and hidden while desktop cover view open); `BottomSheet.can_open = has_queue && compact`; when queue empties: close sidebar, close compact sheet, dismiss cover view alongside hiding bar.
- `auto_open_queue` pref: on `queue-started` signal or restored queue at startup, if pref true, not compact, sidebar not already shown → show sidebar once player bar revealer starts (frame-ready helper `start_when_frames_flow`) or immediately.
- Sidebar position pref `sidebar_position` "left"|"right"; `set_sidebar_on_right` changes split view. Window controls move to whichever pane owns the edge (`apply_window_controls_position`, queue panel hosts `WindowControls` start/end).
- Collapsing split view at ≤750 px; when uncollapsed restores explicit sidebar state.

**Compact (<500 px)**
- Breakpoints: `≤750 px` → `split_view.collapsed = true`. `≤500 px` → show/reveal `ViewSwitcherBar` and `apply_compact(true)`; unapply → `apply_compact(false)`.
- `apply_compact(compact)`:
  - sets `ui.set_compact`, `is_compact`.
  - compact: closes desktop cover view; header title becomes `WindowTitle`; `player_bar.set_compact(true)`; moves player bar revealer + ViewSwitcherBar into `sheet_bottom_bar` (set as `BottomSheet.bottom_bar`, reveal on; `player_bar.set_sheet_bar(true)`); hides sidebar; attaches `ExpandedPlayer` as `BottomSheet.sheet` and sets compact; `expanded_player.set_compact_mode(true)`.
  - desktop: restores `ViewSwitcher` as title; `player_bar.set_compact(false)`; closes sheet; detaches bottom bar (keeps sheet parented with can_open false); `expanded_player.set_compact_mode(false)`; restores sidebar state next idle; calls `home/explore/library.set_compact(compact)`; `sync_player_bar_visibility`.
- Expanding: desktop `main_stack.set_open(true, true)`; compact sets sheet if needed, `player_bar.set_expanded(true)`, `bottom_sheet.set_open(true)`. `BottomSheet.open` notify → when open resets `expanded_player.show_player_page()`; when closed `player_bar.set_expanded(false)`. `SheetStack.open-changed` → `player_bar.set_expanded(open)`, visibility/back updates.
- Expanded player on compact opens with bottom sheet; sheet has drag handle and drag-to-open gesture via AdwBottomSheet.

**Theming / appearance** (`src/ui/appearance.rs`)
- Pref keys `blurred_background`, `dynamic_accent`, `tinted_background`. Triggered on `thumbnail-url`, `video-id`, `queue-length` change, appearance pref changes, dark-mode change, accent/high-contrast changes.
- Three parts combined into one display-wide CSS provider (priority USER+1) loaded once per change; waits up to 1.5 s for in-flight blur/accent (retry every 100 ms); deduplicates identical sheet.
- **Blurred background**: fetch cover → `cover_effects::get_blurred_cover` on tokio → cached PNG `<cache>/covers_blurred/<sha1(url)>_b42_s720_{dark|light}.png`; output 720 px, Gaussian blur radius 42; dark: median luminance → 0.025, highlight cap 0.12; light: blend toward white until 2nd-percentile luminance 0.35, gain ≤ 3.0. Sets window class `cover-bg-active`; CSS sets window background image `url(file)` cover no-repeat + `background-color var(--window-bg-color)`; `BLUR_OVERRIDE_CSS` makes chrome/toolbar views/nav/list rows/headerbar/sidebar/drawer transparent, switches `.banner-scrim` gradient, `.songs-list` and `.home-speed-tile` translucent alpha(currentColor, 0.1/0.18/0.25), popover row hover, toggle:checked `@toggle_checked_bg`.
- **Dynamic accent**: `cover_effects::get_dominant_color` (in-memory LRU `COLOR_CACHE` keyed by url; shares raw-thumb disk cache `<cache>/thumbs/<sha1(url)>` with blur: 128 px Lanczos thumb, 32-bin median-cut quantize, filter lightness 0.12..0.95 and chroma ≥ 0.045, score `min(chroma,0.18)*share^0.3*exp(-((L-0.62)/0.32)^2)`; monochrome fallback median lightness clamped 0.35..0.85 if cover detail ≥ 0.05, else none).
  - Solid accent = clamp lightness to [0.45,0.85], then `ensure_contrast(solid, #242424 dark / #fafafa light, 3.0)`.
  - Standalone accent = `ensure_contrast(solid, view_bg, contrast_target)`; view_bg = mix(#1e1e1e dark / #ffffff light, solid, 0.08). `contrast_target()` = WCAG **AA (4.5)** normally, **AAA (7.0)** under `adw::StyleManager.is_high_contrast()`.
  - Accent fg = `best_foreground(solid, 3.5)`.
  - Emits `@define-color accent_bg_color`, `accent_color`, `accent_fg_color`, optional tint block, `toast` background mix(#28282a, accent, 0.12) / white text, `toggle:checked` var(--card-bg-color), `.inline` transparent, `banner` var mix(#3e3e42, accent, 0.12). Adds class `tinted`.
  - **Tinted background** (only with dynamic accent): dark palette mixes accent 10% into `window_bg_color #111113`, `view_bg_color #0e0e10`, `headerbar_bg_color #171719`, `headerbar_backdrop_color #111113`, `popover_bg_color #1b1b1d`, `dialog_bg_color #1b1b1d`, `card_bg_color rgba(255,255,255,.08)`, `sidebar_bg_color #212123`, `sidebar_backdrop_color #1b1b1d`, `sidebar_border_color rgba(0,0,0,.36)`, `secondary_sidebar_bg_color #1a1a1c`, `secondary_sidebar_backdrop_color #161618`, `secondary_sidebar_border_color rgba(0,0,0,.25)`. Light mixes accent 12% into `window_bg_color #fafafb`, `view_bg_color #ffffff`, `headerbar_bg_color #ffffff`, `headerbar_backdrop_color #fafafb`, `popover_bg_color #ffffff`, `dialog_bg_color #fafafb`, `card_bg_color #ffffff` 6%, `sidebar_bg_color #ebebed`, `sidebar_backdrop_color #f2f2f4`, `sidebar_border_color rgba(0,0,3,.07)`, `secondary_sidebar_bg_color #f3f3f5`, `secondary_sidebar_backdrop_color #f6f6fa`, `secondary_sidebar_border_color rgba(0,0,0,.07)`. `TINT_COMMON` maps panel/theme legacy names to window/view/accent.
- **Derived colors** (always recomputed; last block of sheet):
  - `playing_fg`: ensure contrast of standalone accent over row bg = mix(view_bg, solid, 0.18), at max(contrast_target, AAA 7.0) → always 7.0.
  - `blur_panel_bg`/`blur_panel_bg_weak`/`toggle_checked_bg`: dark `rgba(18,18,20,.55/.35)` / `rgba(255,255,255,.14)`; light `rgba(255,255,255,.65/.45)` / `rgba(255,255,255,.65)`.
  - `blur_sidebar_bg`: OKLCH overlay of typical backdrop luminance toward accent (15% chroma) at 16% opacity, contrast-separated to ratio 1.17 (lighter in dark, darker in light).
  - `visualizer_bar`: overlay_clear_of backdrop base, accent standalone at alpha 0.6, against label fg, contrast target.

**Color tokens / `resources/style.css`**
- No standalone light/dark palette: base colors come from libadwaita named colors (`@window_bg_color`, `@view_bg_color`, `@accent_bg_color`, `@accent_color`, `@accent_fg_color`, `@card_bg_color`, `@headerbar_bg_color`, `@popover_fg_color`, `@destructive_color`, `@borders`, currentColor) and CSS vars `var(--window-bg-color)`, `--view-bg-color`, `--card-bg-color`, `--accent-bg-color`, `--headerbar-bg-color`, `--sidebar-bg-color`.
- Static fallbacks in CSS: `@playing_fg: color-mix(in oklab, @accent_color, @view_fg_color 60%)`; `@toggle_checked_bg: @card_bg_color`; `@blur_sidebar_bg: alpha(@sidebar_bg_color, 0.16)`.
- Font stack: `"Adwaita Sans", "Cantarell", "Noto Sans CJK JP", "Noto Sans CJK SC", "Noto Sans CJK TC", "Noto Sans CJK KR", sans-serif`. Base app font 11 pt at 96 dpi on macOS/Windows (`gtk-font-name "Adwaita Sans 11"`, xft dpi 96*1024; Windows slight hinting/grayscale).
- Explicit values: radii 12 px cards/rows/`song-row`/`home-speed-tile`/`lyrics-line`, 16 px `.artist-horizontal-item`/`.library-card`, 18 px `.cover-desktop`, 12 px `.playlist-cover`/`.card-cover`, 8 px song img/download icon/`.home-speed-cover`, 6 px `.player-bar-cover`/`.queue-cover`/`.home-section-cover`, 4 px `.add-to-playlist-cover`, 2 px `.explicit-badge`/lyric dots? `9999px` avatar/theme swatches, `999px` `.category-chip`, 12/12/0/0 `.banner-top-rounded`.
- Sizes/spacing: song row min-height 56 px (compact 44), padding 8 (compact 6), thumb 56 / compact 44; card sizes 150 default / 130 compact, min 100, grid spacing 12, strip spacing 16 / compact 8; `.playlist-cover` 200 / compact 180; `.explicit-badge` 16×16, 10 px font weight 800; `.home-speed-tile` padding 8 (compact 6), tile cover 56 / 44; `.lyrics-line` padding 14/16, radius 12, opposite-voice left padding 120, lead-voice right padding 120; `.lyrics-osd-btn` 34×34; `.sheet-toggles > toggle` min 56×40; `.category-chip` padding 6/14, radius 999, weight 500; `.queue-panel.sidebar .queue-actions` padding 21px 12px 19px; `.view-all` padding 2×8, min-height 0; `.donation-banner` padding 24×18, gradient `#613583 → #9141ac`, white text, pill buttons alpha(white,.2)/.3; theme swatches follow = white/`#202020` diagonal split, light `#fff`, dark `#202020`; explicit badge alpha(currentColor,.15); playing row bg `alpha(mix(@accent_bg_color,#ffffff60,0.1),0.3)` and list row playing `alpha(@accent_bg_color,0.18)`; song download icon diagonal gradient accent mix white .28 → accent → black .18; `.player-scale` etc in `ui/mod.rs` runtime CSS; `.progress-scale` (cover view) trough 6 px/4 radius, highlight 4 px radius 2, white 14 px slider on hover; `.playing-bar` 4×22 radius 2 accent scaleY .36/1 over 300 ms; `.cover-visualizer` translateY 14px; `.player-visualizer` translateY 10px; `.queue-badge` white text shadows, fade 150 ms; `.queue-cover > image` brightness(.55) on hover/playing.
- Key CSS classes (for parity): `rounded`, `avatar`, `avatar-menu-header`, `themeselector`, `banner-top-rounded`, `banner-scrim`, `banner-text`, `read-more-link`, `song-row`, `song-row-button`, `list-item-bin`, `playing`, `cover-desktop`, `song-img`, `song-index`, `song-download-icon`, `artist-horizontal-item`, `live-icon`, `explicit-badge`, `playlist-cover`, `queue-header`, `home-section-header`, `home-section-title`, `home-section-strapline`, `home-speed-tile`, `home-speed-scroll`, `home-speed-cover`, `home-speed-title`, `library-card`, `card-cover`, `card-cover-img`, `card-download-icon`, `home-section-cover`, `playlist-view`, `queue-panel`, `queue-list`, `queue-scroller`, `queue-row`, `queue-cover`, `queue-badge`, `queue-actions`, `queue-summary`, `sidebar-title`, `sidebar`, `lyrics-view`, `lyrics-scroller`, `lyrics-list`, `lyrics-split`, `lyrics-line`, `lyrics-line-label`, `lyrics-line-sub`, `lyrics-interlude`, `opposite-voice`, `lead-voice`, `lyrics-osd-btn`, `lyrics-source-list`, `lyrics-line-static`, `liked-button`, `disliked-button`, `donation-banner`, `mx-preferences`, `sheet-toggles`, `view-all`, `category-chip`, `timing-value`, `sheet-bottom-bar`, `player-bar`, `sheet-bar`, `player-scale`, `progress-scale`, `player-drawer`, `compact`, `cover-bg-active`, `tinted`, `accent`, `dim-label`, `title-1/2/3`, `heading`, `caption`, `body`, `numeric`, `caption-heading`, `monospace`, `pill`, `suggested-action`, `destructive-action`, `flat`, `circular`, `boxed-list`, `songs-list`, `navigation-sidebar`, `add-to-playlist-list`, `compact-popover`, `drop-above`, `drop-below`, `drag-handle`, `home-section-icon`.
- Platform CSS extras: cover view (`progress-scale`, `cover-visualizer`), song playing indicator, player bar; macOS window shadow reset; cover-view lyrics split collapses at ≤735 px and switches to horizontal layout under media query `max-height: 480px and min-aspect-ratio: 16/9 and min-width: 620px`.

### 2.2 Home tab (`src/ui/pages/home.rs`)

- Data: `home::get_localized_home(api, labels, 25)` (labels = localized client for translations); signed-out or with local signals also `local_feed::build(api, Signals::read(local))`, merged via `local_feed::merge` (local shelves ahead of YouTube's, dropping same-name YouTube rows). If YouTube feed lacks Quick picks, `local_feed::quick_picks` from first shelf seeds.
- States: `loading` (spinner "Loading…"), `feed`, `status` (`StatusPage` icon "user-home-symbolic", title "Home", description "Your music feed will appear here." plus retry button variant or offline message). `load_home_data(force)` guard: loads once unless forced; `refresh()` forces.
- Render: `home::arrange(sections)` → `(dial_items, ordered_sections)`:
  - Quick picks grid/dial at top from quick-picks shelf (or Listen again fallback), title "Quick picks" (translated), rows 3 desktop / 4 compact, tile width 280 (320 compact, min 200), spacing 8, bleed 8, peek 32; speed tile = cover 56 (44 compact) + title (max 2 lines, ellipsis max 12 chars natural) + kind subtitle; playing state highlights; tap plays with `activate_item_with_radio` (plays whole shelf then radio from last track).
  - Shelves: "Long listens" and dial shelves use speed-dial grid (4 rows). Otherwise header with optional strapline (uppercased small label), strapline thumbnail 30 px if present, optional icon from `home::section_icon(title)`, title (`title-2 home-section-title`), then:
    - if song items ≥ max(3, 66% of items) → boxed song list (`song_list::song_row`: 56 px thumb, title + explicit badge, subtitle with kind icon/artist, click plays from that shelf via `activate_item_with_radio`, right-click/long-press item menu; Play Next/Add to Queue for songs).
    - else horizontal card strip (`MediaCard` 150/130 px, hover arrows, edge fade, right-click menu).
  - Buckets ordering: library, listen again, discover, forgotten leading the feed (`home::BUCKETS`); podcast shelves kept except "Long listens" preserved; empty shelves dropped.
- Playing indicator tracked by `PlayingTracker`. Compact resizing updates cards/strips spare tile sizing.

### 2.3 Explore tab + search results (`src/ui/pages/explore.rs`)

- Data (`explore::load_explore(api, labels, charts_country)`): parallel `get_explore`, `get_mood_categories`, `get_charts(country)`; if feed fails, categories/charts still used; feed carries fallback mood/genre rows. Data: `ExploreData{feed: {moods_and_genres, new_releases, new_videos, trending}, categories, for_you, charts: Option<Charts>}`.
- Feed layout (page order): 
  - Pills sections: "Moods & Moments" (moods minus For You), then "Genres" or "For You & Genres" (lead = for_you then genres minus for_you; Podcasts pill prepended to genres). Pills scroll horizontally (20 shows then "View All" → `NavRequest::AllMoods`). Click pill → `NavRequest::Category{title, params}`.
  - "New Albums & Singles" (≤10), "New Music Videos" (≤5), "Trending" (≤5) as card strips/row sections.
  - **Charts**: heading "Charts" + country `DropDown` from `explore::country_options(codes)` (stores `charts_country` pref and reloads); chart strips "Trending" (videos), "Daily", "Weekly", "Genre Charts", and "Top Artists" list ≤20 with rank number, trend arrow (up/down/flat), avatar, name, subscribers; click artist → artist page; click chart playlist/album → page.
- Search results (`show_results(query)`):
  - Trims; empty → show Explore. Same query no-op. Aborts in-flight previous search.
  - Offline → `local_results(downloads.all(), query)` (matches title/artist/album) as results.
  - Online → `search_all(api, query)` (unfiltered + Songs + Artists + CommunityPlaylists + Albums merged/deduped). Loading state "Searching…". Error → toast "Search failed: {err}" + empty results.
  - Render: toggle `adw::ToggleGroup` tabs (only non-empty): "Main" (compact same) with "Top Result" section only if top_result present + "Relevant Results"; "Songs"; "Artists"; "Community Playlists" (compact "Playlists"); "Other results" (compact "Other") containing "Albums", "Videos", and "More results" (episodes). Empty page: status "No results" / "Nothing found for \"{query}\"".
  - Each section: heading + boxed list; song/video rows use `SongRow` with search style (56 px thumb, title, kind+artist subtitle, duration, like button, menu); non-playable rows use simple row with subtitle + item menu. Activating a row plays the playable pool of that section (queue title "Search: {query}") or navigates by kind. Right-click/long-press opens item/song menu.
  - Paged sections ("Songs", "Artists", "Playlists", "Albums"): "Show More" button when continuation token available; loads `search_more`; duplicate items ignored; on error toast "Could not load more results"; button label "Loading…" while fetching.
- Search tab toggle reset: when Explore page is re-shown with no results, resets to Explore.

### 2.4 Library tab (`src/ui/pages/library.rs`)

- Header/tab row: toggle buttons "Library" / "Uploads"; library actions: Sort dropdown ["Recent","Oldest","Name (A-Z)","Name (Z-A)"] persisting `library_sort` (default 0), view toggle button (grid ↔ list, persisted `library_view_mode`, default `grid`; icon indicates next mode, tooltip "Switch to list view"/"Switch to grid view"); uploads actions: "All Uploaded Songs" (icon `audio-x-generic-symbolic`) → `win.open-uploads`; "Upload Songs" (`document-send-symbolic`) → `ctx.nav.pick_uploads()`.
- Sections:
  - Library: "Playlists" (with "+" New Playlist button, `list-add-symbolic`), "Albums", "Artists".
  - Uploads: "Albums", "Artists"; empty label "No uploaded music".
  - Each section = header + `ListBox` (list mode) or `CardGrid` (grid mode), virtualized via `MediaObject` store + search filter (`CustomFilter` matches title/author/album case-insensitive) + sorter (pinned ids first `LM, SS, SE, DL, LOCAL_LIKED`, then chosen sort; sort stable by position). Section hidden when empty.
  - Pinned/special cards: `LM` Liked Music, `SS`/`SE` automatic playlists, `DL` "Downloads" injected at index 1 of Playlists (opens `win.open-downloads`), `LOCAL_LIKED` "Liked Songs" + local playlists (ids `LOCAL_*`) after/among account lists; signed-out library shows Downloads, Liked Songs, local playlists + local albums/subscriptions.
- Load: fills from `library_cache.json` first (five sections as `SavedLibrary`); on map reload if not loaded within 2 s; on `authenticated` property: authenticated → load, else if auth state is `Anonymous`/`Invalid` → clear (Unverified keeps rows); auth watch: `Anonymous` → `load_library(true)` to show local items; loads remote via `library::library_playlists/albums/subscriptions/upload_albums/upload_artists`; writes library cache; `apply_offline_state()` greys (insensitive) library cards without downloaded/cached rows, cached playlists stay live.
- Cards/rows: grid card = square cover (150/130 px, local cover preferred for downloads), 1–2 line title, subtitle (album: artist • year; playlist: count/"Playlist"; artist: subscribers), download badge overlay if downloaded, playing highlight if current track; list row = small cover + title + subtitle; click navigates or `win.open-downloads`/uploads.
- Card menus (right-click/long-press; via `context_menu`):
  - Playlist/album/artist common menu from `show_item_menu_with` plus extras:
    - local playlist (not liked): "Delete Playlist" (confirm).
    - signed out saved album/playlist: "Remove from Library"; subscribed artist: "Unsubscribe".
    - upload album: "Delete Album" (confirm).
    - own account playlist: "Delete Playlist"; saved playlist: "Remove from Library".
  - Actions: Play / Play Next / Add to Queue (collections, fetched lazily), Remove All Downloads, Open Album/Open Playlist/Go to Artist, Go to Artist (on collections with artist), Start Radio, Copy Link.
- New playlist dialog: title, description, visibility Public/Private(default)/Unlisted, "Save To" (YouTube Music / This device; default account if signed in else local; hidden signed out). Create: local → `local.create` → refresh library, open page; online → `playlists::create_playlist` + `await_playlist` → callback; empty title ignored; error toast "Could not create the playlist". On created: refresh library and navigate to playlist page.
- `filter_content(text)` updates all sections' filters (including uploads) and toggles empty sections.
- `invalidate_card(playlist_id)` clears thumbnail/forgets texture and splices card to force re-render.
- Refresh (`refresh(on_done)`): reload with spinner overlay "Refreshing Library..."/"Loading uploads...".
- Auth state: signing out also clears remote caches (`caches.clear_library_ids` when channel switched).

### 2.5 Playlist / Album page (`src/ui/pages/playlist.rs`, helpers `track_list.rs`, `track_row.rs`)

- Serves: user playlists, Liked Music (`LM`/`VL...`), albums (`MPRE`, `OLAK`, uploads `FEmusic_library_privately_owned*`), podcasts (`MPSP...` or bare PL with no header tried as show), radios, virtual pages "DOWNLOADS", "UPLOADS", local playlists (`LOCAL_*`).
- Structure: `adw::ViewStack` pages `loading` (spinner) / `content`; content is a one-column `GridView` (`gridview.playlist-view`, class for CSS) inside `ClampScrollable` max 1024, with flattened model = [1-item header store with header widget] + filtered `TrackObject` store. Header contains:
  - Cover (`CoverImage`, `playlist-cover`; right-click/long-press menu: "Copy Cover URL", "Edit Playlist" if editable; preview loads local/edit cover; mirrored to `<music>/Playlists/<title>.jpg`; sidecar `.jpg.url`).
  - Title (`title-1`), description (collapsible, 3 lines preview, "Read more"/"Show less" link, truncation at word boundary), meta line (author/links to artists via `artist:` URI, privacy label "Public/Private/Unlisted" or "Playlist"/"Podcast", year, song/episode count), stats line (duration / views etc.), lazy-loaded description.
  - Buttons: "Play" (suggested pill), shuffle circular button, library/save star button (`non-starred-symbolic`/`starred-symbolic`; tooltip "Add to Library"/"Remove from Library"; hidden on own/local/virtual; toggles rating via `rate_playlist` or local saved store), "More Options" (`view-more-symbolic`) menu.
  - Sort row (shown when tracks and not album): sort dropdown (7 orders: Default, Title (A-Z), Artist (A-Z), Album (A-Z), Duration, Most viewed, Recently added), direction toggle button (asc/desc icon), inline content spinner, multi-select toggle ("Select multiple songs").
  - Selection bar (when multi-select): "{n} selected", Play selected, Add selected to playlist (popover), Remove selected from playlist (visible for own/editable, `user-trash-symbolic` destructive), overflow menu (Select All / Deselect All), Cancel (X icon).
  - Empty label "This playlist has no songs".
  - Loading-more spinner below list.
- More menu (built lazily on open): "Play Next" (play all next), "Add to Queue", "Add all to Playlist…" (popover), "Start Radio" (online and id), "Copy Link" (not local), "Download All", "Remove All Downloads", and if owned: "Edit Playlist", "Delete Playlist".
- Interactions:
  - Row click (plain) plays from that row using the live filtered/rendered queue order with `QueueSource` = page id/title; in multi-select toggles tick instead; checkbox in row toggles selection; row drag handle reorders (own/local pages) via `TrackRowHost::move_row` + backend move; Track row shows: cover/playing indicator, checkbox (multi), track number (album), title + explicit badge + downloaded badge, artist line (links to artists/album), duration, like button overlay, download icon.
  - Row right-click/long-press menu (`show_song_menu`): Play Next, Add to Queue, Go to Artist, Go to Album, Start Radio, Add to Playlist…, Download / Remove Download(s), Refresh Metadata, selection actions (when multi: "Add {n} to Playlist…", "Remove {n} from playlist" etc.), Copy Link, plus host extras (Remove from playlist for own pages, Delete upload for upload tracks).
  - Play button: plays all tracks in shown order with page `QueueSource`; shuffle button starts shuffled. Selected play plays only selected.
  - Sort: changing sort calls `TrackList::set_order`; "Most viewed"/"Recently added" fetch per-playlist metric lazily (`playlist_view_counts` / `playlist_added_dates`), cached via `caches().sort_metric`; unavailable or partial shows toast/warning; rows without metric keep original order at end; tracks source order changes only on drag reorder: own account playlist calls `playlists::move_playlist_items` (optimistic local list update, error toast); local playlist calls `local.reorder_tracks`.
  - Filter: search bar filters rows (title/artist lowercased) with 150 ms debounce; keeps sort/selection; "Select All" selects only visible matches.
  - Loading: if offline → cached disk playlist or "You're offline" empty; otherwise: optimistic initial data from card (title/thumb/author, "Loading tracks..."); renders cached tracks (`caches().cached_tracks` / `PlaylistDiskCache`) immediately when present; then fetches: local (`local.details`), disk cache header (`caches().disk().get`), live details (`get_playlist`/`get_album`/`get_podcast`/`get_upload_album`) after 2 s auto-refresh delay when content already shown; chunked row population (first 40, batches of 80); load more on scroll near bottom (within 200 px) up to `INITIAL_LIMIT=200` initial; background full fetch if short of track count; updates totals/duration; writes disk cache 1.5 s after fetch (no-regression guard); `refresh_in_place()` clears caches and spinners.
  - Cached page knows ownership/editable (is_owned) even before live fetch; Edit/Delete visibility follows ownership and auth/local id.
  - Edit dialog: Title EntryRow, Description EntryRow, Visibility Combo (Public/Private/Unlisted), Playlist Cover row with "Choose File..." → `FileDialog` filter image/jpeg+png → `crop_dialog::show` (square crop, output 512, capped 1024) → temp PNG; "Save" optimistically updates UI, closes, calls `save_edits`: local → `local.edit` + copy cover to playlists dir + forget texture + reload; online → `edit_playlist` (if changed) + `set_playlist_thumbnail` (if image) + mirror cover + mark sidecar + `forget_texture` + `refresh_library_card` + drop cached tracks + reload playlist + refresh library.
  - Delete dialog (owned): heading "Delete Playlist?", body with title, Cancel / Delete (destructive); local → `local.delete`, refresh library, pop page; online → `delete_playlist`, invalidate cache, clear library ids, pop; errors restore content.
  - Upload track removal/delete: confirms "Delete Upload?" / row deletion with `uploads::delete_entity`, toast, refresh.
  - Downloads: each row shows download badge; download queue events update row badges live; "Download All" calls `ctx.download(tracks, title, id)` (requires online else toast "Downloads need an internet connection"); "Remove All Downloads" confirms. "DOWNLOADS" page lists `downloads.all()` (downloads page tracks) and reloads when `Event::Removed` arrives.
  - Podcasts show "Podcast" instead of privacy; episode counts labelled; episodes hide audio-version logic (backend).
  - Header title handover: scrolling >50 px emits page title to window; page unmap clears title.
  - Compact: header centers vertically/horizontally; smaller cover (CSS 180 px).
  - Link format helpers produce `music.youtube.com` links for Copy Link.

### 2.6 Artist page (`src/ui/pages/artist.rs`)

- Data: `artist::get_artist(api, channel_id)` → `ArtistData{name, description, views, channel_id, shuffle_id, radio_id, subscribers, monthly_listeners, subscribed, thumbnails, banner, is_channel, songs: SongSection, albums/singles/videos/playlists/featured_on/related: CardSection}`. Plain user channels get visual header (is_channel: hide Play/Shuffle/Radio).
- Header: banner (`CoverPicture` uncropped, `FadeBottomBin` with fade active only in blur mode) height 260 px / compact 200; info box overlaid at top 160 / 120: avatar/cover, name, subscribers + views line (translated via `i18n::youtube`), description (Wikipedia attribution stripped, whitespace normalized, preview 280 chars + "Read more"/"Show less" toggle), action row: "Play" (suggested pill; plays top songs), Shuffle, Radio, Subscribe star button (`starred-symbolic`/`non-starred-symbolic`, tooltip "Unsubscribe"/"Subscribe", `liked-button` when on). Banner right-click menu: "Copy Banner URL".
- Subscribe: signed out → `local.set_subscribed` + refresh library; signed in → `artist::subscribe/unsubscribe` + `caches().set_subscribed`; optimistic toggle, revert on error.
- Radio: `player.start_radio(None, Some(radio_id), name)` else first top song `start_radio(Some(vid), None, name)`.
- Sections in order: "Top Songs" (song list, default limit 5/10 with "Load More" and "View All" → Discography with params/browse id), "Albums", "Singles & EPs", "Videos", "Playlists", "Featured On", "Fans Might Also Like" (each horizontal `MediaCard` strip with View All → Discography page). Top-songs rows: cover/playing, title + explicit, artist line, duration, like button, menu; clicking a song plays the section queue from that row; queue source title is `"{artist} - {Section}"` sourced from the artist channel id; grid sections navigate on click / start radio from card menu.
- Section item menus: song menu / item menu with extra "View All" handled by header; cards navigate; artist cards open artist page.
- Compact: smaller banner/info offsets, strip spacing 8.

### 2.7 Discography page (`src/ui/pages/discography.rs`)

- Data: `playlists::artist_albums(api, channel_id, params, limit)` or raw channel grid (`raw_parse_channel_content`); initial items may come from artist section.
- Layout: justified `CardGrid` of `MediaCard`s (albums/singles/songs) with `CardList`; infinite scroll `CardGrid`/scroller near bottom loads more (spinner), `has_more`; compact adjusts card size; filter_content filters by title/artist; clicking item navigates/plays; right-click item menu (Play, Play Next, Add to Queue, Remove downloads, Open..., Start Radio, Copy Link, extras).

### 2.8 Category page (`category.rs`) & All moods (`all_moods.rs`)

- Category page: `load_category(params, title)` → `explore::get_category_page` (or localized variant for translated titles; podcasts key uses `get_podcasts_page`). Renders sections in order: song shelves (≥66% songs) as boxed lists previewing 5 rows with "View All" raising limit to 1000; other shelves as horizontal card strips; right-click item menus; title handover at 50 px scroll; compact spacing. Offline/failed shows status/retry.
- All moods: list of pills (`Category`) in a boxed list (`ListBox`), click → `NavRequest::Category`; `display_title(title)` translates the category row title (e.g. "Genres" → "Genres", "Moods & Moments" etc.); filter_content filters rows; header title set.

### 2.9 History page (`src/ui/pages/history.rs`)

- Signed in: `history::get_history(api)` → `Vec<HistoryEntry{track, played: heading, feedback_token}>`; cached in `library.db` `history_cache` row (`history::cached_history/cache_history`), painted first then refreshed. Offline signed in: cached entries or "History requires an internet connection."; load/refresh from server.
- Signed out: `local.play_history(500)` with local headings computed in local time: Today / Yesterday / This week / Last week / then month name (or "Earlier"); duplicate video per heading dropped; empty text "Songs you play without signing in appear here. They stay on this device."; local empty text vs signed-in empty text "Your listening history will appear here after you play something."
- Render: sections under YouTube's headings (bulk row building: first 24 rows synchronously, then idle batches of 4 ms); row = `SongRow` list style with title, artist • album subtitle, duration, like, menu; click plays from that row through the flat history list with `QueueSource("HISTORY", "History")`.
- Row menu extras: "Play" (first in Queue section) and "Remove from History" (if signed out → local `forget_plays` + reload; signed in with token → optimistic removal from entries + cache, then `remove_history_items(api,[token])`).
- Header title handover >50 px; compact margins 12.

### 2.10 Preferences (`src/ui/preferences.rs`, `preferences_lyrics.rs`)

`adw::PreferencesDialog` with 5 pages (icons/names): "General" (`general`, `preferences-system-symbolic`), "Appearance" (`appearance`, `preferences-desktop-appearance-symbolic`), "Lyrics" (`lyrics`, `format-justify-fill-symbolic`), "Services" (`services`, `network-workgroup-symbolic`), "Advanced" (`advanced`, `applications-engineering-symbolic`). Phone breakpoint `max-width: 500sp` hides combo-row subtitles and uses short group descriptions. Every row writes `prefs.json` and applies live.

**General**
- Account group: "Account" title; signed out: row "Not signed in" subtitle "Sign in to YouTube Music to access your library. Playlists and likes stay on this device until then." + "Sign In" button (opens login). Signed in: avatar (photo loaded via cover::load_texture), name (markup-escaped), handle, "Sign Out" destructive button (closes dialog, triggers `win.logout`).
- Channel expander (only signed in): title "Channel", subtitle "Loading channels…" → loads `client.accounts()`. 0/1 account → "This account has no other channels"/disabled; >1 lists rows with avatar, name, handle/byline, check mark; subtitle shows current channel or "Google account"; click switches channel (`account_page_id` pref, `client.set_channel`, clears caches, toast "Now using {name}", reload library) or toast error.
- Playback group:
  - "Background Playback" switch → `background_play` (default true).
  - "Restore Queue on Startup" expander (switch) → `restore_queue` (default true); child "Play on Startup" → `autoplay_on_start` (default false).
  - "Open Queue When Playback Starts" → `auto_open_queue` (default false).
  - "Prefer Song Versions" → `prefer_song_versions` (default true; `net::twins::set_enabled`).
  - "Start a Radio from Songs" → `radio_from_songs` (default false).
  - Linux only: "Lower Volume for Other Players" → `duck_for_other_players` (default false).
  - "Normalize Volume" → `normalize_volume` (default true; `player.set_normalize_volume`).
  - "Record Plays to History" combo ["Immediately","After 30 seconds","Never"] → `history_mode` default "immediate" (`player.set_history_mode`).
  - "Force Offline Mode" → `force_offline` (default false; `net::offline::set_sealed` + `win.force_offline_changed`).
- Downloads group:
  - "Audio Format" combo ["Opus (smallest)","MP3 (universal)","M4A (Apple)","FLAC (lossless)","OGG (Vorbis)"] keys opus(default)/mp3/m4a/flac/ogg; subtitle "Songs are saved to {folder}".
  - "Folder Structure" combo ["Artist / Album / Song","Artist / Song","No folders"] keys artist_album(default)/artist/flat; on change runs `downloads.migrate_layout()` (background, toasts "Reorganizing downloads...", result messages), if busy toast defer.
  - "Download Folder" row + "Change…" → folder picker → if different: busy check toast "Wait for downloads to finish first"; confirm "Move Your Downloads? N downloaded song(s)...", responses Cancel / Leave Them / Move Them; move → `downloads.move_folder` (toast "Moving downloads...", error resets); either way saves `download_folder` and relaunches (toast if relaunch fails).
  - "Use Songs Subfolder" → `use_songs_subdir` (default false) + reorganize.
  - "Download Liked Songs" → `download_liked` (default false; `player.set_download_liked`).
- Updates group: "Release Notes After Updates" → `show_release_notes` (default true); "Donation Prompts" → `show_donation_prompt` (default true).
- Language group (only if catalogs compiled): "Language" combo ["System Default", ...languages] → `language` pref (empty system default); choosing shows Alert "Restart Mixtapes?" body "The language changes after a restart. Playback stops." responses Later / Restart Now (spawns current exe and quits; failure toast).

**Appearance**
- Theme group: "Blurred Cover Background" → `blurred_background` (default false; live `appearance_pref_changed`); "Dynamic Cover Color" expander → `dynamic_accent` (default false); child "Tinted Background" → `tinted_background` (default false).
- Layout group: "Queue on the Right" → `sidebar_position` "right"/"left" (default left; live `set_sidebar_on_right`).
- Visualizer group (description "Bar visualizer beneath the cover art in the expanded player"): "Enable Visualizer" → `visualizer_enabled` (default true, toggles both visualizers visible); "Bar Count" scale 16..100 step 4 → `visualizer_bars` default 56 (widget accepts 8..100 clamp); "Smoothing" scale 1.1..3.0 step .05 → `visualizer_smoothing` default 1.5 (widget fallback 1.8); scales disabled when visualizer off.

**Lyrics** (`preferences_lyrics.rs`)
- Search Queue group (description "Tried from the top down. Switch one off to skip it."): numbered provider rows (all 9: Apple Music, Unison, BetterLyrics, BiniLyrics, QQ Music, NetEase, LRCLIB, YouTube Captions, YouTube Music) each with provider blurb, move up/down buttons (disabled at ends), enable switch. Reorder writes `lyrics_provider_order`; toggle writes `lyrics_providers_disabled`; refuses to disable last enabled provider (toast "Keep at least one lyrics provider enabled"). Rebuild deferred to idle.
- Matching: "When to Stop Searching" combo ["Quality-aware" (quality default), "Strict"] → `lyrics_match_mode`.
- Second Line: "Show" combo [Off, Auto(default), Romanization, Translation, Background] → `lyrics_second_line`; immediately calls `apply_display_prefs` on both live views.
- Effects: "Level" combo [Off, Subtle, Full(default)] → `lyrics_effects`; "Emulate Word Timing" switch → `lyrics_line_sweep` (default true). Active Line Size row sensitive only if level != off.
- Text Size: "Lyrics Size" scale 0.5..1.45 step .05 default 1.0 → `lyrics_font_scale`; "Active Line Size" scale 1.0..1.3 step .01 default 1.2 → `lyrics_active_scale`.
- Cache group: "Clear Cached Lyrics" destructive button → `lyrics.cache().clear_all()`, toast "Cleared {n} cached track(s)"/"No cached lyrics to clear", refresh both views.

**Services**
- Discord Rich Presence group: "Connection Status" row showing worker status ("Connected"/"Disconnected"/"Disabled", refreshed every 1 s, translated); "Enable Discord RPC" → `discord_rpc_enabled` (default true; `discord.set_enabled`, updates presence); "Status Display" combo ["App Name (Mixtapes)","Artist","Song Title"] keys app_name/artist(default)/song_title → `discord_rpc_status_display`; "Hide on Pause" → `discord_rpc_hide_pause_enabled` (default false); "Show Play/Pause Icon" → `discord_rpc_small_icon_enabled` (default true). Rows sensitive only when enabled.
- Scrobbling group (description "Submit the tracks you play to Last.fm and ListenBrainz"): "Enable Scrobbling" switch default from scrobbler (`scrobble_enabled`, default true) → `scrobble_enabled`; "Send \"Now Playing\"" → `scrobble_now_playing` (default true); rows for Last.fm and ListenBrainz with Connect/Disconnect buttons: if connected subtitle "Connected as {name}"/"Connected", button "Disconnect"; else "Not connected"/last error, button "Connect". Last.fm: if not configured (no API creds) subtitle "This build ships without Last.fm API credentials", disabled. Connect Last.fm → request token, Alert "Authorize Mixtapes" with spinner, opens browser URL, polls every 2 s up to 300 s; on success toast; timeout toast "Last.fm authorization timed out". Connect ListenBrainz → Alert "Connect ListenBrainz" with PasswordEntryRow "User Token", "Get Your Token" link, Cancel/Connect; toast on success/error. "Queued Listens" row visible when pending > 0, subtitle "{n} play(s) saved while offline, retried automatically".

**Advanced**
- Troubleshooting: "Renderer" combo ["Default (recommended)","NGL","Legacy GL","Vulkan","Cairo (Software)"] (Vulkan filtered on macOS) → `gsk_renderer` (next launch); "Enable Debug Logs" → `config.json debug_logs` (applied live via tracing filter reload); "Stream Info (Debug)" row (activatable, chevron) → `win.show_stream_info()`.
- Reset group description "Sign out, clear settings and caches, and run the setup again. Downloads and playlists kept on this device stay."; "Reset Mixtapes" destructive ButtonRow → confirm "Reset Mixtapes?" body "This signs you out, clears your settings and every cache, and restarts into the setup. Downloaded songs and the playlists and likes kept on this device stay." Cancel / "Reset and Restart" → logout, stop player, delete prefs.json, `library_cache.json`, `cache.db`, `scrobbler.json`, `scrobble_queue.json`, `album_track_counts.json`, `noseek_vids.json`, `playlist_cache/`, whole `cache_dir`; relaunch + quit; failure toast.

### 2.11 Onboarding wizard (`src/ui/onboarding.rs`)

- `pending(ctx)`: if `onboarding_done` true → false; if `login_skipped` true or auth not `Anonymous` → call `finish(ctx)` (marks done, marks release notes seen, sets login_skipped if Anonymous) and return false; else true.
- `adw::Dialog` title "Welcome", content 460×540, `NavigationView` pages (tag/page title):
  1. `welcome` "Welcome": status icon app id, "Welcome to Mixtapes"; buttons "Get Started" (suggested pill → account), "Skip Setup" (flat → close).
  2. `account` "Account": status "Your YouTube Music Account" description; "Sign in with Google" pill → login modal (on success: reload library, toast "Signed in", then `after_sign_in`); "Continue Without an Account" flat → extras.
     - `after_sign_in`: `client.accounts()`; if >1 channels push `channel` page ("Which Channel?" status, list rows with avatar/name/handle/check for current/selected, click saves `account_page_id`, `client.set_channel`, clears caches/loads library, toast on failure, then extras); else go extras.
  3. `extras` "Settings": heading "A Few Settings" / "Each of these lives under Preferences too."; switches: Discord Rich Presence (`discord_rpc_enabled` + discord.set_enabled + presence update), Scrobbling (`scrobble_enabled` + scrobbler.set_enabled), Dynamic Cover Color (`dynamic_accent` + appearance), Blurred Cover Background (`blurred_background` + appearance), Release Notes After Updates (`show_release_notes`); "Continue" pill → done. Clamped max 500, scrollable.
  4. `done` "Done": status "You're All Set" description; "Start Listening" pill (closes dialog); line "Mixtapes is free. If you like it, you can support my work."; Ko-fi + GitHub Sponsors pill buttons.
- Closing dialog at any step calls `finish(ctx)` (sets `onboarding_done`, marks release notes seen, sets `login_skipped` if anonymous).
- Failure paths: channel switch failure toast "Could not switch the channel".

### 2.12 Release notes (`src/ui/release_notes.rs`)

- Data: newest `<release>` from embedded `com.pocoguy.Muse.metainfo.xml` (`version`, `date`, summary paragraph, first `<ul>` items as Changes, further `<ul>` as Fixes, optional `<url type="details">`). `current_version()` falls back to crate version.
- `due(ctx)`: `show_release_notes` (default true) and `last_seen_version != current_version()`. `mark_seen` writes `last_seen_version`.
- Dialog: title "What's New", content width 560, min 300×400; header bar blank flat; scrolled notes (viewport `scroll-to-focus(false)`): title "What's New in {version}?", "Released on {date}", summary, "Changes"/"Fixes" headings with bullet list, closing "Thanks for reading, and have a great day!", "Full Release Notes" pill → URL (details_url or `https://github.com/m-obeid/Mixtapes/releases/tag/{version}`).
- Donation banner (if `show_donation_prompt`, default true): purple gradient, text "This version of Mixtapes was made possible by users like you!" + support line + Ko-fi and GitHub Sponsors buttons (wrap box). Desktop: pinned as toolbar bottom bar (style Flat); at width ≤500 sp: moves into scroll content.
- Used also from main menu "What's New". Demo hooks force write `onboarding_done`/`last_seen_version` when dialogs close as normal.

### 2.13 Login (`src/ui/login.rs`)

- `adw::Window` modal transient, 520×640, title "Sign in to YouTube Music"; header bar with "Skip" button (closes window → `set_login_skipped(paths, true)` if not authenticated).
- Linux: `webkit6::WebView` loading `LOGIN_URL` (`https://accounts.google.com/ServiceLogin?ltmpl=music&service=youtube&uilel=3&passive=true&continue=https%3A%2F%2Fmusic.youtube.com%2Flibrary`); UA spoofed as desktop Firefox 147; JS/WebGL/localStorage/DB enabled; watches `resource-load-started` for URL containing `music.youtube.com/youtubei/v1/browse`, reads Cookie & Authorization headers, requires `SAPISID` cookie, falls back to cookie jar; then `YtMusic::login(headers)` (writes headers_auth.json, validates). Status label colors: blue "Signing in...", green "Signed in.", orange "Not signed in yet, the session has no SAPISID cookie.", red error / "The server did not accept the session. Try again." / cookie read failure. Success calls `on_success`.
- Windows/macOS: native webview via wry/WebView2 (Windows) or WKWebView host child window, same cookie capture/status flow; Windows error text mentions WebView2 runtime.
- `set_login_skipped(paths, bool)` writes `login_skipped`; `login_skipped(paths)` reads default false.

### 2.14 Lyrics view (`src/ui/widgets/lyrics_view.rs`, `lyric_rows.rs`)

- Two live instances (desktop cover view sidebar, expanded player "lyrics" page), registered in thread-local list so pref updates reach both; only the mapped one scrolls.
- States: loading (36 px spinner), empty (`StatusPage` icon `format-justify-fill-symbolic`), lyrics list.
- **Fetch**: on current `video-id` change, or `refresh`; offline uses `lyrics.cached_lyrics`; online `lyrics.get_lyrics`. Generation guard drops stale results. No result: "No lyrics" + offline "No lyrics are saved for this song. They load once you are back online." / online "Nothing matched automatically. Try another source, or search by name." No track: "Not playing" + "Play a song to see lyrics."
- **Rows**: synced lines from parsed LRC/TTML (word/syllable parts, translations, romanizations, background vocals, opposite/lead voice indent classes); each row is a `ListBoxRow` with `lyrics-line` class, label painted via Pango markup; active line centered; click line seeks to its start; static lines non-activatable; interludes of ≥5 s drawn as animated dots; effects per `lyrics_effects` off/subtle/full: word/karaoke sweep alpha (future words α=0.32, active α=1.0, lerp speeds 0.18/0.34), sweep synthesized for line-synced when `lyrics_line_sweep`, active-line scale, glow, blur/distance fade (max 3.5 px, 0.65/line), line color transitions 600 ms; user scroll pauses autoscroll 4 s; seek jump threshold 1.5 s clears sweeps; tapped line seeks with 600 ms settle guard; resize recenters active line on allocation.
- Font: base em 1.82, sub 1.16 multiplied by `lyrics_font_scale` via display-wide CSS provider (`apply_font_scale`); active line scale `lyrics_active_scale` applied when painting.
- **Source picker** (`view-more-symbolic`, `lyrics-osd-btn` OSD circular button top-right; popover with stack pages `sources` (width 200), `matches` (340), `search` (340); max height computed from available space below button ≥160):
  - Sources page: heading "Lyrics source"; list sorted by prefs full order (disabled at bottom) of cached provider results, each with provider name, timing summary ("word-level"/"line-synced"/"plain text" + "Pinned" if preferred), check when active, chevron button if `provider_supports_matches` → matches page; spinner row while providers still fetching (opened triggers background `lyrics.fetch_alternatives` streaming sources as they arrive); always "Search by name…" row; "Write lyrics…"/"Edit my lyrics…" row → editor dialog; if preferred source exists: "Use automatic choice" + "Pinned to {preferred}" → `cache.clear_user_choice` + refresh.
  - Clicking a source: pins via `cache.set_preferred` and shows its cached result.
  - Second line section (only if track has romanization/translation/background): heading "Second line"; options Off/Auto/Romanization/Translation/Background vocals, check active, click writes `lyrics_second_line` and updates both views.
  - Timing section (only if synced): heading "Timing"; [Earlier] [value e.g. "+0.25 s", reset] [Later]; steps ±0.25 s, value 2 decimals with sign, reset at 0 disabled; writes per-track/source offset via `lyrics.offsets().set` (stored at `<data>/lyrics_offsets.json`).
  - Matches page: back button, title source name, loading "Searching…", list of `LyricsMatch` rows (title, artist, duration, source) from `lyrics.fetch_provider_matches(source, query, 8)`; click chooses via `lyrics.choose_match` (pins + user_choice), closes, shows result.
  - Search page: back button, heading "Search by name", `SearchEntry` placeholder "Song title" (prefilled with track title, focus, enter triggers search); results list from `lyrics.search_manually(query, artist, duration, 4)` across providers with source label; click chooses match; "Nothing found" when empty.
  - Popover closes on selection; reopens on `sources` page; popover size fixed before show to avoid GNOME dismissal.
- **Lyrics editor dialog** (content 560×620): title "Edit Lyrics" if own lyrics exist else "Write Lyrics"; Cancel / Save buttons in header; `TextView` monospace wrap word-char; hint "Plain text works. For timing, start a line with [01:23.45]. For word by word timing, put <01:23.45> before each word, or paste TTML."; if existing own lyrics, "Delete My Lyrics" destructive button (deletes own lyrics + clears user choice + refresh). Save writes `lyrics.own().save(video_id, text)` (empty deletes), `cache().set_preferred(video_id, None)`, refresh. Own lyrics are stored per video at `<data>/my_lyrics/<video_id>.lrc`.
- `apply_display_prefs()` re-reads prefs and rebuilds rows without refetch; updates font scale CSS.

### 2.15 Queue panel (`src/ui/queue_panel.rs`)

- Sidebar and expanded-player queue page share one widget. Root `Box.background.queue-panel` width request 200.
- Header (`adw::HeaderBar`, flat, no native window buttons): title MarqueeLabel (`sidebar-title`) showing `queue_source_title` (hidden when empty), caption `queue-summary`: "{n} tracks · {h} h {m} min" (omits time if unknown durations; hours only past 60 min). Hosts optional `WindowControls` start/end for sidebar edge.
- Bottom action bar (toolbar `queue-actions`): shuffle toggle (`media-playlist-shuffle-symbolic`, active + accent class per state; tooltip "Shuffle Queue"), repeat button (icons `media-playlist-consecutive-symbolic` Off / `media-playlist-repeat-symbolic` All / `media-playlist-repeat-song-symbolic` Track; accent when on; cycles Off→All→Track→Off), "Add all to Playlist" (`list-add-symbolic` → AddToPlaylistPopover, adds all queue tracks), "Clear Queue" (`edit-clear-all-symbolic` → `player.clear_queue()`).
- List: one-column `GridView` over `PlayerState.queue_model()` (ListStore of `QueueEntry`), only attached while mapped; rows: drag handle, 36 px cover with badge overlay (index number on hover, play/pause icon `media-playback-pause/start-symbolic` on current; cover darkened; classes `queue-row`/`playing`/`flat`), title, artist ("Unknown" when empty). Click row → `play_queue_index` unless current. Right-click/long-press (or `show_song_menu`) with extra "Remove from Queue" (hides play_next/add_to_queue). Drag reorder handle → `move_queue_item` with above/below class.
- Auto-centering: when `current-index` changes and user hasn't scrolled away (`following`), center current row next frame; map centers without animation and reattaches model; scroll-away shows floating circular OSD button "Go to the Playing Song" (go-down icon) which re-centers and resumes following.
- Empty queue: header title hidden, summary "0 tracks".

### 2.16 Player bar (`src/ui/player_bar.rs`)

- `Box.player-bar` with 5 px-ish seek `Scale` (`player-scale`) on top, content row below: 48 px cover button (opens album: track.album id/name; if missing asks watch playlist and navigates or toast "No album for this track"); title `MarqueeLabel` (`heading`, "Not Playing" when empty) + artist link buttons (caption, ellipsis, `, ` separators; click `NavRequest::Artist`); controls row: timings label "m:ss / m:ss" (or "LIVE"), previous, play/pause/spinner stack (spinner when Loading or Playing with duration ≤0; icon play/pause), next, volume button (icon volume-high/medium/low/muted) + hover-revealed volume scale (80 px, 0..1, Right slide 250 ms), like button (circular removed), queue toggle (`music-queue-symbolic`, toggles sidebar), overflow `MenuButton` (`view-more-symbolic`) with popover, expand button (`go-up-symbolic`, "Expand player").
- Seek: scale 0..duration (or 0..1 live, insensitive live/unseekable/Loading/Paused with duration 0); 800 ms guard after user seek ignores position updates; mouse wheel over scale nudges 2 s per notch, applied after 100 ms settle (`scroll_seek`); LIVE label replaces times and knob disabled (pause still live).
- Volume hover: revealer on mouse enter/leave; mute button toggles `set_mute(!muted)`; slider updates `player.set_volume` unless updating from state.
- Responsive folding on desktop (tick): thresholds: like shown inline if width ≥720, queue ≥640, volume ≥560; fewer than 2 folded → none folded (three-dot hidden); folded controls move into overflow popover (like, queue, volume in canonical order; reinserted relative to next/prev control).
- Compact (`sheet_bar` / compact): hides desktop-only controls? (expanded player replaces) and reveals tap/drag/swipe handling: tap (not on button/slider/menu-button) toggles expand; drag up (dy<-15) expands (claims gesture); on desktop drag-up via `watch_drag` drives SheetStack; compact swipe left/right skips next/prev (cooldown 500 ms).
- Controls call `Player`: previous, next, toggle_play, seek, set_mute, set_volume; queue/expand callbacks wired by window; `set_expanded` changes expand icon/tooltip; `set_queue_active` reflects sidebar open; `cover_url()` accessor. State bindings: title/artist/thumbnail-url/video-id/like-status → metadata refresh; status/duration/queue-length/live → controls; position → position; volume/muted → volume.

### 2.17 Desktop cover view (`src/ui/cover_view.rs`)

- Full-window player shown as `SheetStack` sheet over browser on desktop; root `adw::Bin` with `ToolbarView`:
  - content `BreakpointBin` (min 150×150) containing `OverlaySplitView` class `lyrics-split`: content = cover column; sidebar end = `LyricsView` (width fraction 0.55, min 360, max 900, background transparent via CSS).
  - Cover column: big `CoverPicture` in 1:1 `AspectFrame` (max clamp 512, margins 48/16), overlaid hidden hover toggle? (toggle is in bottom bar on desktop: a `ToggleGroup.round` with "Player" (`folder-music-symbolic`) and "Lyrics" (`format-justify-fill-symbolic`)), metadata row: `MarqueeLabel` (`title-3`, "Not Playing") + artist link buttons (`heading`, opacity .7, click navigates artist and dismisses) + `LikeButton` (hidden if no video); controls over visualizer: progress scale (`Transport` with play size 48, icon 20, skip size 0 = hides prev/next? see Transport: skip size 0 hides skip buttons; volume button yes), time row pos/dur, volume/prev/play/next/more row (`view-more-symbolic` menu), visualizer height 80 (`.cover-visualizer`) behind controls (can_target false); transport includes volume popover.
  - Bottom bar: center toggle Player/Lyrics; end "Queue" toggle (`music-queue-symbolic`, mirrors sidebar) and "Collapse player" (`go-down-symbolic`, dismisses cover view); margins 12 side, 8/19 top/bottom.
- Interactions: switch to Lyrics opens split sidebar (if collapsed, forces sidebar shown and hides cover column opacity 0); closing sidebar returns to Player and persists `lyrics_shown_desktop` pref; at ≤735 px split collapses; short landscape media query (`max-height:480px and min-aspect-ratio:16/9 and min-width:620px`) makes cover beside controls, cover frame fixed width, clamp max 900, margins reduced; cover drag-down drives SheetStack; background click (not on controls) dismisses; visualizer active only while mapped and status Playing; more menu built on each track change: Song menu with hide `[play_next, add_to_queue, goto_artist, goto_album]` + extra "Stream Info (Debug)" (Section Debug) → stream info dialog; prefix "cv".
- Stream Info dialog (`present_stream_info` in expanded_player.rs): calls `player.stream_debug(false)`, shows AlertDialog heading "Stream Info" with selectable wrapped monospace label; responses "Close" (default/close) and "Copy" (fetches `stream_debug(true)`, copies to clipboard, toast "Stream info copied").

### 2.18 Expanded player / phone sheet (`src/ui/expanded_player.rs`)

- Root `Box` (margin-top 32) with `adw::ViewStack` and `ToggleGroup.round.sheet-toggles` icons-only: Player (`folder-music-symbolic`), Queue (`music-queue-symbolic`), Lyrics (`format-justify-fill-symbolic`) with tooltips; `show_page(name)` selects; `show_player_page()` on sheet open.
- Player page (scrollable overlay base with height probe for natural height ~3000): carousel (`adw::Carousel`, spacing 16, interactive) inside 1:1 `AspectFrame` with margins 24; pages = cover per queue entry around current (window ±31 max, preload radius 5, placeholders for entries without art; playing track falls back to bar cover). Swipe/tap rules: only follows settle when listener touched recently (<800 ms since last movement; gesture baseline resets after 600 ms gap), settled on integer page (|pos-round|≤0.001), moved ≥0.5 page from gesture start (`swiped`); a tap that snaps back does nothing; a settle with no movement re-centers carousel on playing track; carousel centers current page when metadata/queue changes or sheet first maps (repeat on first frame after layout if closed). Below: metadata row (MarqueeLabel title `title-3`, artist link buttons, LikeButton hidden if no video), transport (play size 64, icon 24, skip 48, volume popover), visualizer height 85 behind controls (class `player-visualizer`, can_target false), More button (`view-more-symbolic`) menu same as cover view (prefix "ep", extra Stream Info (Debug)).
- Queue page: dedicated `QueuePanel` widget; Lyrics page: dedicated `LyricsView`.
- `set_compact_mode(bool)`: when compact true shows/uses sheet layout (compact class toggles); no-op-ish on desktop (sheet stays parented).
- `slow_swipe_for_demo(covers)`, `show_stream_info()`, `visualizer()`, `set_on_dismiss` (used by dismiss? expanded player dismiss handler set by window), external page toggle resize.
- Carousel sync: `sync_carousel` rebuilds cover list around queue current and updates page offset; user input tracking.

### 2.19 Context menus (`src/ui/context_menu.rs`)

Menu sections in fixed order: `Queue`, `Nav`, `Actions`, `Remove`, `Clipboard`, `Debug`. Built as `gio::Menu` + per-anchor `SimpleActionGroup` prefix, `PopoverMenu` popped at pointer (`popup_menu` sets pointing rect, unparents after close).

**Song menu** (`build_song_menu`, options: `prefix`, `hide` list, `extras: Vec<MenuAction>`, `nav`, `selection: Vec<Track>`, `ctx`, `album: Option<(title,id)>`):
- Queue: "Play Next" / "Play {n} Next" → `player.add_to_queue(tracks, true)` + toast "Playing next"/"Playing {n} tracks next"; "Add to Queue"/"Add {n} to Queue" → `add_to_queue(tracks,false)` + toast.
- Nav: "Go to Artist" (if track has artist id) → nav Artist; "Go to Album" (if album id) → nav Album.
- Actions: "Start Radio" (online, single, ctx) → `start_radio(Some(vid), None, title)` + toast "Starting radio..."; "Add to Playlist…"/"Add {n} to Playlist…" → AddToPlaylistPopover; Downloads: "Remove Download"/"Remove {n} Download(s)" (confirm), "Download"/"Download {n} Song(s)" (only pending non-downloaded; needs online for batches, single shows Remove Download if downloaded else Download); "Refresh Metadata" (online, single) → `get_watch_playlist` for current video → `player.refresh_track_metadata(fresh)` + toast "Metadata refreshed"/"No metadata found"/"Failed to refresh metadata" (toast "Refreshing metadata..." immediately); extras merged in section order; multi-select label pluralization.
- Remove: extras only (e.g. "Remove from Queue", "Remove from History", "Remove from playlist").
- Clipboard: "Copy Link" (`https://music.youtube.com/watch?v={id}`) + toast "Link copied".
- Debug: extras (Stream Info).

**Item / collection menu** (`show_item_menu(_with)`):
- If `item.to_track()` exists → song menu with prefix `item`.
- Queue (collections, online or on-device, non-artist): "Play" (replace queue with collection tracks), "Play Next", "Add to Queue" — tracks fetched lazily via `get_album` (MPRE) / `get_playlist` / cached / device tracks (DOWNLOADS from downloads, local from local library), album rows get album cover; artist cards are excluded here (handled separately: "Start Radio" uses artist radio id or top song).
- Actions: "Remove All Downloads" (if any downloaded); "Start Radio" (online, non-device; collections use radio via playlist id `RDAMPL` prefix or watch radio; artist uses `artist_radio` data);
- Nav: "Open Album"/"Open Playlist"/"Go to Artist"; plus "Go to Artist" for album/playlist with artist id.
- Clipboard: "Copy Link" (music.youtube.com playlist/album/channel URL) + toast.
- Extras appended. Disabled/empty states toast "Nothing here is downloaded", "Loading...", "Nothing to play", "Radio unavailable".

**Other menus**:
- Queue row menu: song menu prefix `q`, hide `[play_next, add_to_queue]`, extras `[Remove from Queue]`.
- Playlist page row menu: song menu with selection tracks if multi; hide none? extras include "Remove from playlist" (own/editable, Section Remove) / "Delete upload" for uploads; album/artist link etc.
- Cover menu (playlist): "Copy Cover URL", "Edit Playlist" (editable).
- Banner menu (artist): "Copy Banner URL".
- Selection bar overflow: "Select All", "Deselect All".
- Playlist more menu (described above).
- Lyrics picker (popover, described above).
- Like button long-press/right-click popover: "Dislike" / "Remove Dislike".

### 2.20 Toast / notification inventory

- Header toasts: "Back online", "Offline - downloaded songs still available", "No internet - running in offline mode", "Signed in", "Downloads complete", "Uploads complete", "Already downloaded", "Couldn't play '{title}': reason"/"Couldn't play track: reason", PlayerState `notice` messages, "History requires an internet connection", "Uploaded artists are not available yet", "No album for this track", "Couldn't open your channel", link errors, "Mixtapes cannot open this link"/"Could not open the link".
- Page/action toasts: queue next/add toasts, download/remove download, "Starting radio...", "Radio unavailable", "Refreshing metadata...", "Metadata refreshed", "No metadata found", "Failed to refresh metadata", "Link copied", "Removed from library", "Failed to remove", "Playlist deleted", "Failed to delete the playlist", "Upload deleted", "Failed to delete the upload", "Couldn't create the playlist", "Added to playlist"/"Added {n} tracks to playlist"/"Already in that playlist", "Failed to add to playlist", "Search failed: {err}", "Could not load more results", "Downloads need an internet connection", "Nothing here is downloaded", "Playing {n} track(s) next", "Added {n} track(s) to queue", "Download removed", "Removed {n} Download(s)", "Keep at least one lyrics provider enabled", preferences toasts (reorganize, moving, structure saved, etc.), lyrics picker toasts, stream info copied, demo-only logs.

### 2.21 Dialogs / modals / popovers / menus complete inventory

| Kind | Where | Contents / actions |
|---|---|---|
| Preferences dialog | preferences.rs | 5 pages, rows detailed §2.10 |
| About dialog | window action `win.about` | app icon, name "Mixtapes", developer "POCOGuy", version (metainfo), issue URL GitHub, website, © 2026 POCOGuy, GPL-3.0 |
| Shortcuts dialog | `win.shortcuts` | 3 sections listed §2.1 |
| Login window | login.rs | WebKit/WebView sign-in + Skip |
| Onboarding dialog | onboarding.rs | 4-step wizard |
| Release notes dialog | release_notes.rs | notes + donation banner/buttons |
| Stream info dialog | expanded_player.rs | text + Close/Copy |
| Edit playlist dialog | playlist.rs | Title, Description, Visibility, Cover choose/crop, Save |
| Crop cover window | crop_dialog.rs | "Edit Playlist Cover" 540×680 window, "Crop Playlist Cover" header; drag square to move / drag bottom-right handle to resize (min 50 px, clamped to image); footer buttons "Cancel" and "Save & Use PNG" (suggested); returns 512 px square (caller caps at 1024 px PNG) |
| New playlist dialog | playlist_ops.rs | Title, Description, Save To (YouTube Music/This device), Visibility; Create |
| Delete playlist alert | playlist.rs / library.rs | Cancel / Delete |
| Delete upload alert | library.rs / playlist.rs | Cancel / Delete (album or track "Delete Upload?") |
| Remove downloads alert | context_menu.rs | Cancel / Remove ("Remove {n} Download(s)?") |
| Already in playlist alert | playlist_ops.rs | "Already in Playlist", Cancel / Skip Duplicates / Add Anyway |
| Remove selected from playlist | playlist page | no confirm dialog: removes immediately (`remove_selected_from_playlist` → local remove / network `remove_playlist_items`), toast "Removed {n} track(s)" or error toast |
| Move downloads alert | preferences.rs | Cancel / Leave Them / Move Them |
| Reset Mixtapes alert | preferences.rs | Cancel / Reset and Restart |
| Language restart alert | preferences.rs | Later / Restart Now |
| Last.fm authorize alert | preferences.rs | spinner, Cancel, auto-close on poll |
| ListenBrainz connect alert | preferences.rs | token entry, Get Your Token link, Cancel / Connect |
| Lyrics editor dialog | lyrics_view.rs | Cancel/Save, text view, hint, Delete My Lyrics |
| Add-to-playlist popover | widgets/add_to_playlist.rs | search entry, playlist rows (cover, title, count) recents first, "No playlists", "New Playlist…" |
| Download progress popover | download_queue.rs | rows title/status/progress/cancel |
| Upload progress popover | upload_queue.rs | rows filename/status |
| Primary menu popover | window.rs | theme swatches (Follow/Light/Dark), "Downloaded Songs", "Keyboard Shortcuts", "Preferences", "What's New", "About Mixtapes", "Quit" |
| Avatar menu popover | window.rs | profile header (avatar 48, name, handle), "Your Channel", "Upload Songs", "Listening History" (enabled when authed; channel needs handle), "Sign In"/"Log Out" |
| Overflow popover (player bar) | player_bar.rs | folded like/queue/volume controls |
| Volume popover (transport) | widgets/transport.rs | vertical/horizontal volume scale + mute? (plays popover with slider) |
| Lyrics source picker popover | lyrics_view.rs | sources / matches / search pages, second line, timing |
| Recent searches popover | recent_searches.rs | recent queries + Clear |
| Like/dislike popover | like_button.rs | Dislike / Remove Dislike |
| Song/item/queue/row context menus | context_menu.rs & pages | see §2.19 |
| Playlist row/factory menus | playlist.rs | selection/track actions |
| Playlist more menu / selection overflow / cover menu | playlist.rs | listed §2.5 |
| Directory/folder pickers | preferences.rs | Download folder |
| File pickers | upload_queue.rs, playlist edit | upload files (audio ext), cover image |
| Toasts | window.rs `ToastOverlay` | transient messages |

---

## 3. Preference keys (`prefs.json` unless noted)

| Key | Values / default | Used by / effect |
|---|---|---|
| `color_scheme` | `"default"` (follow) / `"light"` / `"dark"`; default `"default"` | Window action `win.color-scheme`; `adw::StyleManager.color_scheme` |
| `language` | `""` (system) or catalog code; default `""` | `i18n::init` LANGUAGE env at startup; Preferences Language |
| `gsk_renderer` | `"default"` / `"ngl"` / `"gl"` / `"vulkan"` / `"cairo"`; default `"default"` | `bootstrap::apply_gsk_renderer_pref` before GTK (next launch); Windows defaults Vulkan |
| `background_play` | bool, default **true** | Close-to-hide while queue active; tray |
| `restore_queue` | bool, default **true** | `Player::set_keep_session` / session save |
| `autoplay_on_start` | bool, default **false** | `on_startup` → `player.restore_session(autoplay)` |
| `auto_open_queue` | bool, default **false** | Window `auto_open_queue` on queue start/restore |
| `prefer_song_versions` | bool, default **true** | `net::twins::PREF`; audio-version swap |
| `radio_from_songs` | bool, default **false** | `ui::pages::RADIO_PREF`; song activation starts radio instead of shelf |
| `duck_for_other_players` | bool, default **false** (Linux only) | `ducking::PREF`; volume ducking while other players play |
| `normalize_volume` | bool, default **true** | `net::loudness::PREF`; loudness normalization |
| `history_mode` | `"immediate"` (default) / `"after_30s"` / `"never"` | `Player::record_play`, local play log |
| `force_offline` | bool, default **false** | `net::offline::PREF`; sealed network, Online false, Preferences toggle |
| `download_format` | `"opus"` (default) / `"mp3"` / `"m4a"` / `"flac"` / `"ogg"` | `downloads::naming::preferred_format` |
| `download_folder_structure` | `"artist_album"` (default) / `"artist"` / `"flat"` | `naming::folder_structure`, `migrate_layout` |
| `use_songs_subdir` | bool, default **false** | `naming::use_songs_subdir` |
| `download_folder` | string path; absent/empty = `~/Music/Mixtapes` | `Paths::discover` (`MUSIC_FOLDER_PREF`), chosen at next start |
| `download_liked` | bool, default **false** | `Player::set_download_liked` |
| `blurred_background` | bool, default **false** | Appearance blur background |
| `dynamic_accent` | bool, default **false** | Appearance accent from cover |
| `tinted_background` | bool, default **false** | Tint surfaces with accent (requires dynamic_accent) |
| `sidebar_position` | `"left"` (default) / `"right"` | Window split view sidebar side |
| `visualizer_enabled` | bool, default **true** | Both visualizers |
| `visualizer_bars` | number 8..100 (prefs UI 16..100 step 4), default **56** | Visualizer bar count |
| `visualizer_smoothing` | number clamp 1.05..3.0; prefs default **1.5**, widget fallback **1.8** | Visualizer smoothing |
| `discord_rpc_enabled` | bool, default **true** | Discord worker enable |
| `discord_rpc_status_display` | `"app_name"` / `"artist"` (default) / `"song_title"` | Discord status line |
| `discord_rpc_hide_pause_enabled` | bool, default **false** | Hide presence when paused |
| `discord_rpc_small_icon_enabled` | bool, default **true** | Small play/pause badge on art |
| `scrobble_enabled` | bool, default **true** (`Scrobbler::enabled`) | Scrobbling master switch |
| `scrobble_now_playing` | bool, default **true** | Send now-playing |
| `lyrics_provider_order` | JSON array of 9 provider names; default `["Apple Music","Unison","BetterLyrics","BiniLyrics","QQ Music","NetEase","LRCLIB","YouTube Captions","YouTube Music"]` | Lyric chain queue |
| `lyrics_providers_disabled` | JSON array; default `[]` | Disabled providers (kept separate from order) |
| `lyrics_match_mode` | `"quality"` (default) / `"strict"` | Chain stop rank |
| `lyrics_second_line` | `"off"` / `"auto"` (default) / `"romanization"` / `"translation"` / `"background"` | Second lyric line |
| `lyrics_line_sweep` | bool, default **true** | Synthesize word sweep for line-synced |
| `lyrics_font_scale` | float 0.5..1.45, default **1.0** | Lyric base size multiplier |
| `lyrics_active_scale` | float 1.0..1.3, default **1.2** | Active line scale |
| `lyrics_effects` | `"off"` / `"subtle"` / `"full"` (default) | Lyric effects level |
| `lyrics_shown_desktop` | bool, default **false** | Desktop cover view lyrics split open |
| `library_sort` | u64 0..3, default **0** (Recent / Oldest / Name A-Z / Name Z-A) | Library sort |
| `library_view_mode` | `"grid"` (default) / `"list"` | Library layout |
| `charts_country` | string ISO code, default `"ZZ"` | Explore charts country |
| `recent_searches` | JSON array of strings (max 7), default `[]` | Search popover |
| `account_page_id` | string, default `""` | Brand channel `onBehalfOfUser` (`ytmusic::CHANNEL_PREF`) |
| `onboarding_done` | bool, default **false** | First-launch wizard |
| `login_skipped` | bool, default **false** | Suppress startup login prompt |
| `show_release_notes` | bool, default **true** | Post-update release notes |
| `show_donation_prompt` | bool, default **true** | Banner in release notes |
| `last_seen_version` | string, default `""` | Version last shown in release notes |
| `debug_logs` (in **config.json**) | bool, default **false** | tracing filter (`mixtapes=debug,info` vs info,warn) |
| `playlist_recents.json` (cache dir, not prefs) | map playlist_id → unix seconds (max 200) | Add-to-playlist ordering |
| `lyrics_offsets.json` (data dir) | per video/source offset | Lyrics timing offsets |
| `MIXTAPES_MUSIC_DIR` env | overrides music dir at startup | Paths::discover |
| `MIXTAPES_LANGUAGE` env | forces catalog code at startup | i18n::init |

Note: `scrobbler.json`, `scrobble_queue.json` hold service credentials/backlog (not prefs).

---

## 4. Public API surface consumed by UI

### 4.1 `Player` (`src/player.rs`, `Rc<Player>`)

Constants: `STREAM_RETRY_MAX=2`, listen threshold 30 s or half duration, volume echo window 500 ms, `DUCKED_GAIN=0.3`, `PlayEvent::{Started(Track), Refined(Track), Rated(Track, LikeStatus)}`.

Methods:
- Construction/lifecycle: `Player::new(net, downloads, local, audio, events, &paths)`, `start(self: &Rc<Self>)`, `shutdown()`, `on_play(Fn(&PlayEvent))`, `set_history_mode(&str)`, `set_keep_session(bool)`, `restore_session(bool)`, `set_download_liked(bool)`, `set_normalize_volume(bool)`, `set_ducked(bool)`, `offline_changed()`.
- State/read: `state() -> &PlayerState`, `net() -> &NetHandle`, `current_track() -> Option<Track>`, `queue_tracks() -> Vec<Track>`, `repeat_mode() -> RepeatMode`, `bounds() -> Bounds`, `queue_source_id() -> Option<String>`, `queue_is_infinite() -> bool`, `local() -> &Arc<LocalLibrary>`, `pull_visualizer_bands() -> Option<Vec<f32>>`, `async stream_debug(full: bool) -> String`.
- Queue/playback: `stage_tracks(Vec<Track>, usize)`, `play_tracks(tracks, start_index, shuffle, source: Option<QueueSource>, infinite)`, `play_tracks_around_current(tracks, start_index, source, infinite)`, `add_to_queue(tracks, play_next: bool)`, `remove_from_queue(index)`, `move_queue_item(old,new)->bool`, `clear_queue()`, `play_queue_index(index)`, `next()`, `previous()`, `toggle_shuffle()`, `set_shuffle(bool)`, `set_repeat(RepeatMode)`, `extend_queue(Vec<Track>)`, `play_then_radio(self:&Rc<Self>, tracks, start_index, seed:&str, title:&str)`, `start_radio(self:&Rc<Self>, video_id: Option<String>, playlist_id: Option<String>, seed_name:&str)`, `play_link(self:&Rc<Self>, video_id: String, playlist_id: Option<String>)`, `maybe_extend_infinite()`.
- Transport: `play()`, `pause()`, `toggle_play()`, `stop()`, `seek(seconds: f64)`, `set_volume(f64)`, `set_mute(bool)`.
- Ratings/metadata: `set_like_status(VideoId, LikeStatus)`, `rate(VideoId, LikeStatus, known: Option<Track>)`, `refresh_track_metadata(&Track)`, `fill_liked_stubs()`.
- `RefreshEvent`/visualizer bands: audio spectrum consumed by `widgets/visualizer.rs`.

`PlayerState` properties (GObject, observable): `status: PlaybackStatus` (Stopped/Loading/Playing/Paused), `position: f64`, `duration: f64`, `title`, `artist`, `thumbnail_url`, `video_id`, `source_video_id`, `like_status` ("LIKE"/"DISLIKE"/"INDIFFERENT"), `live: bool`, `volume: f64` (0..1), `muted: bool`, `shuffle: bool`, `repeat: RepeatMode`, `current_index: i32` (-1), `queue_length: u32`, `queue_duration: u32`, `queue_source_title`, `authenticated: bool`, `account_name`, `account_handle`, `account_photo_url`.
Signals: `track-error(video_id, title, message)`, `queue-changed`, `queue-started`, `notice(message)`, `seeked(position)`. Methods: `queue_model() -> gio::ListStore` of `QueueEntry`, `is_playing_id(&str)`, `connect_seeked(Fn(f64))`, `emit_*`.

GObject row types to replace:
- `QueueEntry` (state/queue_entry.rs): properties `index: u32`, `title`, `artist`, `video_id`, `thumbnail_url`, `playing`, `paused`; stores `Track`; `new(index, &track, playing, paused)`, `track()`, `update(index,&track,playing,paused)`; `shared_ends(old,new)`.
- `MediaObject` (state/media_object.rs): wraps `MediaItem` for ListStore; `new`, `item()`, `id()`; `sync_store(&gio::ListStore, Vec<MediaItem>)` diff-splice ignoring thumbnail signature.
- `TrackObject` (state/track_object.rs): wraps `Track`; `new`, `track()`, `video_id()`, `with_track`.
- `impl<'a> From<&'a Track> for ...`? UI uses `Track` and `MediaItem` directly.

### 4.2 Model (`src/model.rs`)

- `VideoId(pub String)`; `Person{name, id:Option}`; `Named{name, id:Option}`; `LikeStatus{Like,Dislike,Indifferent}` (`parse`, `as_str`); `PlaybackStatus{Stopped,Loading,Playing,Paused}`; `RepeatMode{Off,Track,All}`; `StreamInfo{uri,format_id,protocol,ext,acodec,title,uploader,thumbnail,is_local,from_cache}`.
- `Track { video_id, title, artist, artists: Vec<Person>, album: Option<Named>, thumb, duration_seconds, like_status, video_type, entity_id, is_explicit, is_live, set_video_id, is_available, track_number }`; methods `is_episode()`, `is_upload()`; `Default`.
- `ItemKind{Song,Video,Album,Playlist,Artist}`: `icon()`, `is_playable()`.
- `MediaItem { kind, id, title, artists, album, thumb, year, item_type, explicit, is_live, duration_seconds, views, count, subscribers, description, playlist_id, like_status }`; helper methods used by UI (`to_track`, `kind_icon`, `kind_word` see model.rs remainder).
- `PlaybackStatus`/`RepeatMode` derive `glib::Enum` (must decouple for GPUI; replace with plain enums + `serde`).

### 4.3 Queue (`src/queue.rs`)

`PREVIOUS_RESTART_THRESHOLD=5.0`; `Step{Load(usize), Restart, Stop, Extend, Stay}`; `Bounds{can_next, can_previous}`; `QueueSnapshot`; `QueueSource{id,title}` + `new`, `shelf(title)`; `Queue` pure-data methods (`tracks`, `track_at`, `current`, `current_track`, `len`, `is_empty`, `shuffle`, `repeat`, `source_id`, `source_title`, `is_infinite`, `bounds`, `armable_next`, `advance`, `finished`, `back`, `jump`, `failed_current`, `adopt`, `snapshot`, `restore`, `replace`, `replace_around_current`, `stage`, `clear`, `insert`, `append`, `clear_current`, `remove`, `move_item`, `adopt_source`, `set_repeat`, `set_shuffle`, `toggle_shuffle`, `swap_current`, `swap_at`, `refine_current`, `refresh_metadata`, `set_like_status`).

### 4.4 UI helper API

- `ui::context` (above), `UiContext::new(player, net, paths, downloads, lyrics, local)`.
- `ui::cover`: `load_texture(net, url, target: Option<u32>) -> async Option<gdk::Texture>` (returns GTK texture — replace with GPUI image handle), `is_downloaded(video_id)`, `cached_track_art`, `init_disk_cache`, `disk_copy(url)`, `disk_path`, `retry_failed()`, `forget_texture(url)`, `cached_texture(url, target)`, `set_track_art_lookup(is_downloaded, cached_art, extract_cover)`; `CoverImage::{new(net,size), in_context(ctx,size), widget, set_size, set_compact, clear, set_placeholder, url, reload, load_track(video_id,url), load(url)}`; `SquarePaintable` GObject; disk cache `<cache>/covers` (limit 4000 files, JPEG/PNG); fallback chain ytimg qualities; high_res_url from `ui/mod.rs` (requests 2× drawn size, strips signatures except `vi_locker`/`/pl_c/`).
- `ui::mod`: `format_time(seconds)` ("m:ss", "h:mm:ss"), `high_res_url(url, target)`, `suppress_hover_while_scrolling(scrolled)`, `style_only_while_shown(host, content)`, `on_background_click(root, on_click)`, `copy_to_clipboard(text)`, `toast(widget, message)`, `load_css()` (stylesheets compiled into GResource `/com/pocoguy/muse/style.css` + runtime CSS constants).
- `ui::cover_view` / `expanded_player` public methods listed §2.17/2.18; `present_stream_info(ctx, anchor)`.
- `ui::appearance`: `Appearance::new(window, ctx)`, `pref_changed(AppearancePref)`, `refresh_derived_colors()`; `AppearancePref{BlurredBackground, DynamicAccent, TintedBackground}`.
- `ui::cover_effects`: `BlurredCover{path, backdrop:(typical,worst)}`, `get_blurred_cover(http, cache_dir, url, dark) -> async Option<BlurredCover>`, `get_dominant_color(http, cache_dir, url) -> async Option<Rgb>`, `cover_detail(&RgbImage) -> f64`, `pick_accent(&RgbImage) -> Option<Rgb>`; pure hand-ported PIL pipeline in `cover_effects/pil.rs` (`Filter`, `GaussianBlur`, `resize`, `thumbnail`, `quantize_median_cut`, normalize).
- `ui::color_utils`: `Rgb=(f64,f64,f64)`, `WCAG_AA=4.5`, `WCAG_AAA=7.0`, `relative_luminance`, `contrast_ratio`, `rgb_to_oklch`, `oklch_to_rgb`, `best_foreground`, `ensure_contrast`, `clamp_lightness`, `gray`, `overlay_for_contrast`, `overlay_clear_of`, `mix`, `to_css`, `from_hex`.
- `ui::widgets::lyrics_view`: `LyricsView::{new(ctx), widget, refresh, apply_display_prefs, live_views(), ...}`; `widgets::lyric_rows` pure helpers `Effects::from_pref`, `second_line_for(line, mode)`, `is_non_latin`, `synthesize_parts`, `normalize_parts`, `find_interludes`, `Part`.
- `ui::widgets::visualizer`: `Visualizer::{new(ctx, height), widget, set_bar_count(n), set_smoothing(v), set_active(bool)}` (constants `THRESHOLD_DB=-80`, gravity .0028, Monstercat default 1.8, bars default 56, spectrum 128 bands).
- `ui::widgets::transport`: `Transport::{new(player, play_size, icon_px, skip_size), vol_btn, prev_btn, play_btn, next_btn, scale, pos_label, dur_label}` (skip_size 0 hides prev/next? used desktop cover view 48/20/0 and expanded 64/24/48); `SEEK_GUARD=800ms`, volume popover.
- `ui::widgets::media_card`: `CardOptions{title_lines, subtitle, fallback_icon, custom_icon}`, `MediaCard::{new(ctx,item,opts), widget, item, connect_clicked, set_compact, set_card_size}`; sizes `CARD_SIZE_DEFAULT=150`, `COMPACT=130`, `GRID_SPACING=12`, `GRID_LINE_SPACING=12`, `STRIP_SPACING=16`, compact 8.
- `ui::widgets::card_grid`: `CardGrid::{new, set_cards(&CardList, compact), append, remove_all}`, `CardGridLayout`, `CardLayout`, `column_size(width, base)`; card size clamp 110..190, padding 20.
- `ui::widgets::scroll_box::HorizontalScrollBox::{new, widget, set_edge_fade, hadjustment, set_content}` (arrow page buttons, edge fade).
- `ui::widgets::lyrics_view` plus `add_to_playlist::{AddToPlaylistPopover::show(ctx,parent,on_select), mark_playlist_used}`, `sheet_stack::{SheetStack::new(base,sheet), is_open, connect_open_changed, set_open(open,animate), drag(SheetDrag,on_sheet), watch_drag(widget, accepts, report), SheetDrag}`, `playing::PlayingTracker`, `cover_picture::CoverPicture`, `song_row::SongRow`, `song_list::{kind_subtitle, song_row, ...}`, `track_row::{TrackRow, TrackRowHost}`, `drag_scroll::DragScroll`.
- `ui::like_button::{LikeButton::{new(player), widget, set_data(Option<VideoId>, Option<LikeStatus>), set_track(&Track, Option<LikeStatus>)}}` (click toggles Like; long/right-click opens Dislike popover).
- `ui::marquee::MarqueeLabel::{new, widget, set_label, add_css_class}`.
- `ui::playlist_ops`: `add_tracks(ctx, anchor, playlist_id, tracks)` (local vs network, duplicate check dialog), `ask_new_playlist(ctx, parent, on_created(id,title))`.
- `ui::preferences`: `present(win, ctx) -> PreferencesDialog`, `save(ctx,key,value)`, `pref_bool(ctx,key,default)`, `switch_row`, `combo_row`, `scale_row`, `translated`.
- `ui::onboarding::{pending(&App)->bool, present(win,ctx,start:Option<&str>)}`, `DONE_PREF`.
- `ui::release_notes::{current_version, latest, due(&App), mark_seen(&App), present(win,ctx)->Option<Dialog>, donate_buttons(), open_url, Release{version,date,summary,items,fixes,details_url}}`.
- `ui::login::{LoginDialog::new(ctx,parent), set_on_success, present, connect_close, login_skipped, set_login_skipped}`.
- `ui::recent_searches::RecentSearches::{new(paths, entry, on_pick), remember, hide, show}`.
- `ui::crop_dialog::show(parent, pixbuf, on_result)`.
- `ui::context_menu::{Section, MenuAction, SongMenuOptions, build_song_menu, show_song_menu, show_item_menu(_with), confirm_remove_downloads, add_to_playlist_via_popover, popup_menu, collection_action_for_demo}`.
- `ui::download_queue::DownloadQueue::{new(ctx, items_box), start(tracks, album_title, album_id)->usize, clear_later}`; `ui::upload_queue::UploadQueue::{new, set_on_progress, pick_files, queue}`.

### 4.5 Network API (`src/net/**`)

- `NetHandle::{new(rt, paths)->Result, spawn(fut)->JoinHandle, with_resolver(Arc<dyn StreamResolver>), client()->&Arc<YtMusic>, resolver(), tokens(), caches()->&Arc<Caches>}`.
- `ytmusic::YtMusic`: `new(paths)`, `http()`, `api()->Arc<YTMusicClient>`, `localized_api()->Option<Arc<YTMusicClient>>`, `auth_state()->AuthState`, `subscribe_auth()->watch::Receiver<AuthState>`, `is_authenticated()`, `media_auth()`, `browser_headers()`, `validate()`, `login(&str)`, `logout()`, `channel()`, `set_channel(Option<String>)`, `accounts()`, `known_like_status`, `set_known_like_status`, `rate_song(video, LikeStatus)`, `post`, `account_info`; `AuthState::{Anonymous, Unverified, Authenticated(AccountInfo), Invalid(String)}` (`is_authenticated`, `has_session`); `AccountInfo{name, handle, photo_url, ...}`; `Account{name, handle, byline, photo_url, page_id, selected}`; `NetError` with `status()`; `normalize_headers`, `parse_accounts`.
- `browse`: `Browse` trait (`post(endpoint, body)`), `Continuation::{browse,query,limit,pages,collect}`, `Paged{items, error, pages}`/`strict`, `Fixtures`, `Recorder`.
- `search`: `SearchFilter{Songs, Videos, Albums, Artists, Playlists, CommunityPlaylists, FeaturedPlaylists}`, `SearchResults{top_result, items, more}`/`more_for`, `search`, `search_more`, `search_all(api,query)`, `parse_search_response`.
- `explore`: `Category{title, params}`, `ExploreFeed{moods_and_genres,new_releases,new_videos,trending}`, `Trend`, `ChartArtist{item, rank, trend}`, `Charts{countries, videos, daily, weekly, genres, artists}`, `ExploreData{feed,categories,for_you,charts}`, `CategorySection{title, items}`, `load_explore(api, labels, country)`, `get_explore`, `get_mood_categories`, `get_charts`, `get_category_page`, `get_localized_category_page`, `section`, `podcasts` (`PODCASTS_KEY="podcasts"`, `get_podcasts_page`), `country_options`, parsers.
- `home`: `HomeSection{title, strapline, strapline_thumb, items}`, `shown_title`, `shown_strapline`, `get_home(api, limit)` / `get_localized_home(api, labels, limit)`, `parse_home`, `is_long_listens`, `Bucket::{Library,ListenAgain,Discover,Forgotten}`, `BUCKETS`, `classify_section`, `section_icon`, `arrange(sections)->(Vec<MediaItem>, Vec<HomeSection>)`.
- `local_feed`: `QUICK_PICKS_TITLE`, `LISTEN_AGAIN_TITLE`, `Signals::read(&LocalLibrary)`, `is_empty()`, `build(api, signals)`, `quick_picks(api, seed_ids)`, `quick_pick_seeds(sections)`, `merge(local, remote)`.
- `library`: `library_playlists`, `library_albums`, `library_subscriptions`, `upload_albums`, `upload_artists` (all `async fn(Arc<dyn Browse>) -> Result<Vec<MediaItem>, NetError>`), `browse_all` (continuations; two-letter ids first), `playlist()`.
- `items`: parsers (`parse_mixed_item`, `parse_song_row`, `parse_album_card`, `parse_playlist_item(s)`, `parse_watch_playlist`, `parse_episode_card`, `parse_uploaded_item(s)`, `parse_library_sections`, `parse_song_runs`, `parse_duration`, `is_live`, etc.), `DOT_SEPARATOR`, renderer keys.
- `playlists`: `PlaylistDetails{id,title,description,privacy,thumbnails,author,collaborators,year,duration,duration_seconds,track_count,tracks,audio_playlist_id,album_type,like_status}` + `library_card(page_id)`; `saved_id`, `is_savable`; `get_playlist`, `is_podcast`, `get_podcast`, `get_album`, `get_upload_album`, `get_upload_songs`, `WatchPlaylist{tracks, playlist_id, ...}` + `apply_known_audio_versions`, `get_watch_playlist`, `radio_tracks`, `find_audio_version`, `apply_known_audio_versions`, `learn_audio_versions`, `get_album_browse_id`, `rate_playlist`, `edit_playlist`, `remove_playlist_items`, `move_playlist_items`, `tracks_already_in`, `add_playlist_items`, `create_playlist`, `await_playlist`, `set_playlist_thumbnail`, `delete_playlist`, `fetch_library_ids`, `library_ids_of`, `editable_playlists`, `is_own_playlist`, `owns_playlist`, `playlist_added_dates`, `playlist_view_counts`, `raw_parse_channel_content`, `raw_parse_playlist`, `artist_albums`, `channel_grid_as_visitor`, `track_search_text`, `LIKED_TITLE`, `LIKED_DESCRIPTION`.
- `artist`: `ArtistData{...}`, `CardSection{browse_id,params,results}`, `SongSection{browse_id,results}`, `get_artist(api, channel_id)`, `newest_first`, `channel_of_video(api, video_id)`, `resolve_handle(api, handle)`, `subscribe/unsubscribe`.
- `history`: `HistoryEntry{track, played, feedback_token}`, `get_history`, `parse_history`, `remove_history_items(api, tokens)`, `record_play(api, http, auth, video_id)`, `cached_history(store)`, `cache_history`, `forget_cached`, `prepend_cached`.
- `uploads`: `SUPPORTED=["mp3","m4a","wma","flac","ogg"]`, `upload_song(http, headers, file)`, `delete_entity(api, entity_id)`, `artist_songs(api, browse_id, limit)`.
- `covers`: `save_playlist_cover(http, auth, path, url) -> bool`, `mark_mirror(path, url)`.
- `cache`: `Caches::{new, release_kind(_for), set_album_track_count, disk()->&PlaylistDiskCache, cached_tracks, set_cached_tracks, drop_cached_tracks, sort_metric, set_sort_metric, drop_sort_metrics, library_ids, set_library_ids, mark_library, clear_library_ids, library_playlists, set_library_playlists, is_subscribed, set_subscribed, add_subscriptions}`; `LibraryIds{...}`, `SortMetric=HashMap<String,i64>`, `CachedMeta`, `CachedPlaylist`, `PlaylistDiskCache::{new, get, has_tracks, put, invalidate, dir}`; `PlaylistDiskCache` JSON per playlist under `<data>/playlist_cache` (see path).
- `stream`: `StreamResolver` trait, `ResolveError`, `YtDlpResolver`, `DemoResolver`, `StreamCache` (read/write/invalidate under `<cache>/streams`), `write_netscape_cookies`, `helper_command`, `find_executable`.
- `player_endpoint`: `PlayerEndpointResolver::{new, warm}` (VISIONOS player endpoint first, yt-dlp fallback; live HLS).
- `links`: `Link::{Song{video_id, playlist_id}, Playlist(id), Album(id), Artist(id)}`, `SCHEME="mixtapes"`, `is_youtube_url(text)`, `parse(text)`, `resolve(api, text)`.
- `online` (above): `Online::{new(net, paths), add_listener, is_online, probe_now(callback), invalidate}`.
- `offline`: `PREF="force_offline"`, `REFUSAL`, `init(paths)`, `sealed()`, `set_sealed(bool)`, `check()->Result`, `client_builder()`.
- `twins`: `PREF="prefer_song_versions"`, `set_search_client/search_client`, `init(paths)`, `enabled/set_enabled`, `known(video)`, `preferred_id(video)`, `remember`, `other_ids`, `save`.
- `loudness`: `PREF="normalize_volume"`, `init(paths)`, `known`, `set_enabled`, `remember(video, db)`, `gain`.
- `potoken`: `PoTokens::{new(paths), for_video(video)->Option<String>}` (botguard V8 thread / CLI on Windows); `extractor_arg`.
- `ytmusic`/`cache`/`browse` all `Send+Sync`/tokio-agnostic; UI only calls via `NetHandle::spawn`.

### 4.6 Lyrics API (`src/lyrics/**`, pure Rust, no GTK)

`Lyrics::{new(paths, http, ytm), own()->&OwnLyrics, offsets()->&Offsets, prefs()->&LyricsPrefs, cache()->&LyricsCache, provider_names()->[&'static str;9], async get_lyrics(&TrackQuery)->Option<LyricsResult>, cached_lyrics, listed_sources(video)->Vec<(String,LyricsResult)>, alternatives(video), preferred_source, set_preferred_source, clear_preference, fetch_alternatives(&TrackQuery, Sender<Alternative>), provider_supports_matches(source)->bool, fetch_provider_matches(source,&TrackQuery,limit)->Vec<LyricsMatch>, search_manually(query,artist,duration,per_provider)->Vec<LyricsMatch>, augment_result, choose_match(&TrackQuery, source, result)->LyricsResult}`.
- `DEFAULT_MATCH_LIMIT=8`, `DEFAULT_MANUAL_SEARCH_LIMIT=4`.
- `model`: `LyricPart{text,start,end,...}`, `Align`, `LyricLine{text,start,end,bg,bg_text,romanization,translation,parts,voice,opposite,...}`, `LyricsResult{source,synced,lines,rank(),is_word_level(),from_lines}`, `LyricsMatch`, `Alternative`, `RANK_WORD=3/LINE=2/PLAIN=1`, `rank_of`.
- `prefs`: constants and methods listed §3.
- `cache`: `PIPELINE_VERSION=12`, `Entry`, `LyricsCache::{load,get_result,get_alternatives,get_preferred,has_source,add_result,add_results,set_preferred,clear_user_choice,invalidate,clear_all}`; per-video JSON under `<cache>/lyrics`.
- `own`: `OwnLyrics::{new, text(video), get(video), save(video,text), delete(video)}`; `SOURCE="My Lyrics"`; `parse(text)->LyricsResult`, `to_text(lines)`; stored at `<data>/my_lyrics/<video_id>.lrc` (video id must be alphanumeric/`-`/`_`).
- `timing`: `Offsets` (load/save `<data>/lyrics_offsets.json`, `get(video,source)`, `set(video,source,seconds)`).
- `chain`: `TrackQuery{new(video_id,title,artist,duration)}`, `Chain::{new, accept_rank, provider_ready, fetch_one, run, augment, provider_matches, search_manually}`, `Cooldowns`; providers: Apple Music, BetterLyrics, BiniLyrics, NetEase, QQ Music, LRCLIB, YouTube Captions, YouTube Music, Unison.
- `providers`: `Source` trait per provider; `providers::mod`.
- `ttml`/`lrc`/`matching`/`romanize`/`script`/`timing` pure functions.

### 4.7 Downloads API (`src/downloads/**`, pure Rust except one DateTime)

`Downloads::{new(paths, net, lyrics)->(Arc<Self>, Receiver<Event>), store()->&Store, is_downloaded, local_path, downloaded_count, all()->Vec<Entry>, cached_cover, extract_cover, is_queued, progress()->Option<(usize,usize)>, queue_tracks(&Arc<Self>, tracks, album_title, album_id), register_playlist(playlist_id,title,tracks), cancel(video_id)->bool, delete(video_id)->bool, is_busy, move_folder(&Path)->Result<usize>, migrate_layout()->(usize,usize)}`.
- `Event::{Queued{video_id,title}, Named{video_id,title}, Progress{video_id,fraction}, Item{video_id,ok,message}, Advanced{done,total,title}, Removed{video_id}, Idle{downloaded}}`.
- `store::Entry{...}` + `track()`, `Store::{open, is_downloaded, local_path, count, owner_of, entry, all, add, history_cache, set_history_cache, forget, moved}` (SQLite `<music>/.mixtapes/library.db`).
- `naming`: `FORMATS` (`opus/mp3/m4a/flac/ogg` → codec), `FOLDER_STRUCTURES=["artist_album","artist","flat"]`, defaults, `preferred_format`, `codec_for`, `folder_structure`, `use_songs_subdir`, `safe_component`, `download_dir`, `file_name`, `disambiguated_name`, `playlists_dir`.
- `tags::{Tags, write, embedded_cover}`; `m3u::{write, prune, repoint}`; helpers `relayout`, `move_tree`.

### 4.8 Local library API (`src/local_library.rs`, SQLite `local.db` under data dir, pure Rust via rusqlite)

`PREFIX="LOCAL_"`, `LIKED_ID="LOCAL_LIKED"`, `LIKED_TITLE`, `LIKED_ART`, `HERE`, `is_local(id)`.
`LocalLibrary::{open(paths)->Arc<Self>, items()->Vec<MediaItem> (playlists + link + liked), playlist_items(), title_of(id), details(id)->Option<PlaylistDetails>, is_liked(video_id), liked()->Vec<Track>, create(title,desc)->String id, edit(id,title,desc), delete(id), add_tracks(id, &[Track])->usize, reorder_tracks(id, &[&str]), remove_tracks(id, Vec<String>), set_liked(&Track, bool), saved_items()->Vec<MediaItem> (saved albums), is_saved(id), set_saved(&MediaItem,bool), refresh_saved(&MediaItem)->bool, liked_stubs()->Vec<VideoId>, fill_liked(&Track), subscriptions()->Vec<MediaItem>, is_subscribed(artist_id), set_subscribed(&MediaItem,bool), refresh_subscription(&MediaItem), log_play(&Track), recent_plays(limit), play_history(limit)->Vec<(Track,i64)>, forget_plays(video_id), top_plays(since_secs,limit), plays_since(since_secs), track_or_stub(&VideoId, Option<Track>)}`.

### 4.9 Other backend services used by UI indirectly

- `scrobbler::{Scrobbler, Service::{LastFm, ListenBrainz}, SERVICES}`: `enabled/set_enabled`, `set_now_playing_enabled`, `is_connected(service)`, `username`, `pending_count`, `last_error`, `lastfm_configured`, `lastfm_request_token`, `lastfm_finish_auth`, `disconnect(service)`, `listenbrainz_connect(token)`, `muted`; `start(paths, handle)`, `stop`.
- `discord::{Discord, STATUS_DISPLAY_KEYS, STATUS_DISPLAY_DEFAULT, Options::read(&prefs), enabled_pref, build_activity, Snapshot}`: `Discord::{new(bool), set_enabled, is_enabled, status()->String, update(Option<Value>), stop}`. `presence::{wire(&App), update_discord(&App)}`.
- `paths::Paths::{discover, for_tests, music_dir, playlist_cover_path, local_playlist_cover, read_prefs, read_config, update_prefs, data_dir, cache_dir, stream_cache_dir, auth_file, prefs_file, config_file}`, `sanitize_filename`.
- `mpris`/`smtc`/`now_playing`: platform media controls; `mpris::Mpris::start(&App)`, `shutdown`; `tray::start/stop`; `ducking::start(&App)`; `bootstrap::{...}`.
- `audio`: `AudioHandle::{send(AudioCommand), shutdown}`, `AudioEvents{control, telemetry}`, `AudioCommand`, `AudioEvent`, `AudioTelemetry`, `spawn()`, `is_live_uri(uri)`.
- `i18n`: `tr!`, `trn!`, `trc!`, `tr_noop!`, `i18n::gettext`, `youtube`, `format`, `languages()`, `init(&Paths)`, `LANGUAGE_PREF="language"`.

---

## 5. Backend GTK / GLib / GIO / Adw coupling audit (per file)

Legend: `glib` = GLib (main loop, spawn_future_local, DateTime, etc.), `gtk` = GTK4 widgets/types, `gio` = GIO models/application, `adw` = libadwaita, `gdk`/`gdk_pixbuf`, `gst` = GStreamer. Pure Rust means no GTK-family dependency at all (tokio/reqwest/rusqlite/serde allowed).

### `src/*.rs`
| File | GTK-family usage | What for |
|---|---|---|
| `main.rs` | gtk, gdk, glib, gio, adw (+gst init, webkit through ui) | `adw::Application`, resource registration, `gst::init`, `glib::ExitCode`, event loop, app signals, icon theme, window creation, startup/activate/open/shutdown, `glib::timeout_add_local_once` for welcome dialog |
| `bootstrap.rs` | glib | `glib::user_cache_dir` for bundled macOS GStreamer registry path (env setup otherwise pure std) |
| `bootstrap`/`sampler` | sampler uses libc signals, Linux-only; no GTK |
| `model.rs` | glib (`glib::Enum` derive on `PlaybackStatus`, `RepeatMode`) | GObject property enums; rest pure serde types |
| `paths.rs` | glib | `user_data_dir`, `user_cache_dir`, `user_special_dir`, `home_dir`; `read_prefs/update_prefs` pure |
| `player.rs` | glib + gtk::glib, gio prelude | `glib::spawn_future_local` (10 places) to await `NetHandle` handles and apply results on GTK thread, `glib::timeout_add_local_once` (session save debounce), `glib::idle_add_local_once` (delivered metadata), `glib::filename_to_uri` for local downloads; `gio` prelude for ListStore/queue model; otherwise pure logic + `AudioHandle` |
| `queue.rs` | none | pure data |
| `state/mod.rs` | glib, gio | `PlayerState` GObject subclass (`glib::Properties`, `ObjectSubclass`, signals, `gio::ListStore` queue model) |
| `state/media_object.rs` | glib, gio | `MediaObject` GObject wrapper, `gio::ListStore` + `sync_store` |
| `state/queue_entry.rs` | glib | `QueueEntry` GObject with properties for ListView expressions |
| `state/track_object.rs` | glib | `TrackObject` GObject wrapper for playlist flatten model |
| `paths`/`demo.rs` | gtk, gdk, glib, gio, adw | Demo harness: GTK window sizing/snapshots via GSK renderer, `glib` timers, widget tree walking (`find_button`, `collect_scrollers`, `dump_classes`), `adw::ViewStack/ToggleGroup/OverlaySplitView`, `gtk::WidgetPaintable`, `GdkTexture::save_to_png`; demo mode needs replacing with GPUI equivalents or headless test hooks |
| `audio/mod.rs` | gst (88), glib (25) | GStreamer playbin/spectrum/audio-filter/bus; private `glib::MainContext` + `MainLoop` + `timeout_source_new` position ticker + `thread_guard`; `glib::EnumClass/FlagsClass/Type` for GstAutoplugSelectResult & flags; pure tokio/channels otherwise (no GTK widgets) |
| `mpris.rs` | gtk, gio, glib, gdk_pixbuf | D-Bus MPRIS server; `glib::spawn_future_local`/idle to drain commands to GTK thread, `gio::Application::default`; gdk_pixbuf for cover crop/resize/JPEG |
| `smtc.rs` | gtk (Windows only), glib | Windows System Media Transport Controls hidden window; `glib::spawn_future_local` |
| `now_playing.rs` | gtk, glib (macOS only) | macOS Now Playing integration |
| `tray.rs` | gtk, gio, glib (Windows only) | notification-area icon, show window/menu, `glib::idle_add_local_once`, `gio::Application::default` |
| `macos.rs` | gtk, gio, glib, gdk, adw (macOS only) | keychain roots, link handling, app menu, trackpad relabel |
| `presence.rs` | glib prelude | GObject property signal connections on `PlayerState`; wires scrobbler/Discord; otherwise pure |
| `discord.rs` | glib | `glib::uuid_string_random()` nonces only; IPC worker pure std |
| `scrobbler.rs` | none | pure Rust + tokio/md5/serde |
| `ducking.rs` | glib | `glib::spawn_future_local` probe; Linux only |
| `i18n/*` | glib (mod.rs only) | `glib::language_names()`; catalogs/format/plural pure |
| `local_library.rs` | none | pure rusqlite/serde |
| `lyrics/**` | glib in `providers/qqmusic.rs` only (`glib::base64_encode`) | everything else pure Rust/tokio/reqwest |
| `downloads/**` | glib in `downloads/mod.rs` (`glib::DateTime::now_local` timestamp) | otherwise pure Rust (tokio, rusqlite, lofty, image) |
| `net/**` | `net/online.rs`: gtk::glib + glib::spawn_future_local; `net/history.rs`: glib::monotonic_time seed; others none | online probe schedules on UI executor; history seed uses monotonic time; all other net modules pure Rust + reqwest/yt-dlp |
| `lyrics/model.rs` etc | none | pure |
| `session.rs` | none | pure serde JSON session persistence (`<data>/session.json`) |

### `src/ui/**` (all GTK/Adw; core coupling summary)
| File | Main GTK usage / purpose |
|---|---|
| `ui/mod.rs` | CSS providers, `format_time`, high_res_url, hover suppression, background click, clipboard, toast helper |
| `ui/window.rs` | `adw::ApplicationWindow`, HeaderBar, ToolbarView, ViewStack, NavigationView/Page, OverlaySplitView, BottomSheet, ToastOverlay, ViewSwitcher(Bar), SearchBar/Entry, WindowControls, Breakpoints, actions/accelerators, menus, close handler, theme swatches, Avatar, ProgressButton |
| `ui/context.rs` | `glib::spawn_future_local` pump for download events; context structs pure Rust otherwise |
| `ui/appearance.rs` | `gtk::CssProvider`, `gdk::RGBA`, `adw::StyleManager`, window classes, `glib` idle/timeouts, async blur/accent |
| `ui/context_menu.rs` | `gio::Menu`/`SimpleActionGroup`, `PopoverMenu`, `AlertDialog`, gesture controllers, popup pointing |
| `ui/cover.rs` | `gtk::Image`, `gdk::Texture/Paintable` (`SquarePaintable` GObject), `glib`, disk cache pure |
| `ui/cover_effects.rs` | pure image math; glib only for `filename_to_uri`/`from_uri` |
| `ui/color_utils.rs`, `cover_effects/pil.rs` | pure Rust |
| `ui/cover_view.rs` | Gtk/Adw layout: OverlaySplitView, ToggleGroup, BreakpointBin, CoverPicture, Marquee, LikeButton, Transport, Visualizer, LyricsView, SheetStack drag plumbing |
| `ui/expanded_player.rs` | Gtk/Adw: ViewStack, ToggleGroup, Carousel, AspectFrame, ScrolledWindow height probe, CoverPicture, Transport, Visualizer, QueuePanel, LyricsView, AlertDialog stream info |
| `ui/player_bar.rs` | Gtk: Boxes, Scale, Stack spinner, Revealer, Popover, gestures (drag/tap/swipe), tick callback responsive folding, Marquee, CoverImage, LikeButton |
| `ui/queue_panel.rs` | Gtk/Adw: HeaderBar, WindowControls, ToolbarView, GridView + NoSelection + SignalListItemFactory + property expressions, DragSource/DropTarget, Revealer jump button, Marquee |
| `ui/like_button.rs` | Gtk Button/Popover, gestures (click, right, long press), image icons |
| `ui/marquee.rs` | Gtk ScrolledWindow tick animation of label |
| `ui/download_queue.rs` / `upload_queue.rs` | Gtk rows/labels/progress bars, FileDialog, glib timers, channel/GIO |
| `ui/onboarding.rs` | Adw Dialog/NavigationView/StatusPage/PreferencesGroup/Clamp/ScrolledWindow, Gtk buttons; uses login/preferences |
| `ui/login.rs` | Adw Window/HeaderBar, webkit6 WebView (Linux) or wry/WKWebView (Win/macOS), glib main loop spawns, auth capture |
| `ui/release_notes.rs` | Adw Dialog/ToolbarView/Breakpoint/WrapBox/Clamp, Gtk labels/buttons/viewport; roxmltree parsing pure |
| `ui/preferences.rs` | Adw PreferencesDialog/Page/Group/SwitchRow/ComboRow/ExpanderRow/EntryRow/ActionRow/ButtonRow/AlertDialog/PasswordEntryRow, Gtk Scale/Switch/FileDialog/UriLauncher, glib timers, Breakpoint |
| `ui/preferences_lyrics.rs` | Adw PreferencesPage/Group/ActionRow/ComboRow, Gtk buttons/switches, glib idle |
| `ui/playlist_ops.rs` | Adw Dialog/EntryRow/ComboRow/AlertDialog/HeaderBar, glib spawns |
| `ui/crop_dialog.rs` | Adw Window/HeaderBar, Gtk DrawingArea cairo draw, gestures, gdk_pixbuf |
| `ui/recent_searches.rs` | Gtk Popover + SearchEntry parent, buttons |
| `ui/widgets/add_to_playlist.rs` | Gtk Popover/ListBox/SearchEntry/ScrolledWindow, CoverImage, glib popup lifecycle |
| `ui/widgets/alloc`/`card_grid`/`fade_*`/`sheet_stack`/`drag_scroll`/`scroll_box`/`media_card`/`song_row`/`song_list`/`track_row`/`transport`/`visualizer`/`lyric_rows`/`lyrics_view`/`playing`/`cover_picture` | all GTK subclasses/containers/custom snapshot/Gestures/ListViews; pure logic extracted in some (`card_grid::column_size`, `lyric_rows` pure helpers) |
| `ui/pages/*.rs` | Gtk/Adw widgets, ListBox/GridView/custom models, Spinner, StatusPage, ScrolledWindow, gestures, glib timers/spawns; data fetching via UiContext/NetHandle |

**Pure-Rust candidates to keep as-is:** `model.rs` (after dropping glib::Enum), `queue.rs`, `paths.rs` (replace glib dirs with dirs crate or pass paths in), `local_library.rs`, `scrobbler.rs`, `session.rs`, `lyrics/**` (replace one base64 call), `downloads/**` (replace DateTime), `net/**` except `online.rs` (move probe/state to UI-agnostic with callback instead of glib spawn; `history.rs` seed), `i18n/po.rs/plural.rs` (i18n/mod replace language_names), `ui/color_utils.rs`, `ui/cover_effects.rs` + `pil.rs` (except URI helpers), `ui/widgets/lyric_rows` pure helpers, `ui/pages/track_list.rs`, `ui/pages/mod.rs` logic (replace gtk wrappers), demo data model. **Coupled but light:** `player.rs` (only executor/timeouts/URI conversion — port to GPUI foreground executor/spawn + `Url::from_file_path`), `presence.rs` (signals → event bus), `discord.rs` (UUID crate), `audio/mod.rs` (keep GStreamer but remove GLib MainContext/MainLoop in favor of own loop/timer if GPUI; or keep glib main loop only on audio thread), `mpris.rs` (needs D-Bus + image; can drop GTK types, keep zbus/notify — currently uses gtk/gio/glib for main-thread plumbing and gdk_pixbuf for art; port to tokio + image crate). **Fully GTK UI:** all `src/ui/**`, `main.rs` (adw app/window), `state/**` GObject wrappers, demo window/snapshot harness. `net/online.rs` currently depends on glib executor — refactor to plain state + callback, and window supplies timer/network reachability in GPUI.

---

## 6. Exact window.rs details (parity checklist)

- **Window actions** (`install_actions`, all on window `win.*`):
  `quit` (true; `player.stop()` then app.quit), `about` (true), `whats-new` (true), `shortcuts` (true), `toggle-player` (true), `refresh` (true), `search` (true), `preferences` (true), `open-channel` (initially false; enabled if authenticated && handle), `open-upload` (false; enabled authenticated), `open-history` (false; enabled true, synced on auth so actually enabled once authed or always? `set_account_actions_authed` sets open-history true unconditionally), `open-downloads` (true), `open-uploads` (true), `open-upload-artist` (parameter `(String,String)`), `sign-in` (true; enabled !authed), `logout` (false; enabled authed), stateful `color-scheme` (string `"default"|"light"|"dark"`; persists `color_scheme`, applies `adw::StyleManager`).
- Accelerators: as §2.1. `primary_to_platform` swaps `<Primary>`→`<Meta>` on macOS. `window.close`/`window.minimize` accelerators only macOS.
- **Authorisation-driven menu state** (`set_account_actions_authed`): `open-channel` = authed && handle non-empty; `open-upload` = authed; `open-history` = true; `logout` = authed; `sign-in` = !authed.
- **Search** constants & flow §2.1; `applied_filter` stores last filter applied by search bar; switching tabs clears filter and text; closing search on a playlist clears its filter.
- **Network retry/state** §2.1 (`NETWORK_SETTLE=1500ms`, probe interval 15 s, force_offline TTL 10 s, probe timeout 5 s, poll 5 s / 30 s online throttle).
- **Sinks**: `ui.set_download_sink` → `MainWindow::download_tracks` (feeds `DownloadQueue.start`, toast "Already downloaded" if 0, pie 0); `ui.nav.set_upload_picker` → `UploadQueue::pick_files(&window)`; `UploadQueue.set_on_progress` updates upload pie and toasts "Uploads complete" at None; `wire_downloads` listens download events: Queued → progress from `downloads.progress()`, Advanced → fraction, Idle → toast "Downloads complete" (if downloaded > 0), clear queue rows later, hide pie, refresh library; Removed/Progress/Item handled by `DownloadQueue` and playlist page.
- **Drag/drop**: player bar drag-up and sheet drag (`SheetStack` spring physics: projection 0.15 s, velocity settle); compact `BottomSheet` drag; queue list drag reorder + auto-scroll; playlist track drag reorder; context menu long-press.
- **Theming** §2.1; `AppearancePref` triggers `appearance.pref_changed`; `force_offline_changed`, `set_sidebar_on_right`, `visualizers`, `lyrics_views` live hooks.
- **Window state**: default 1040×700; min? none; header title updates; `sync_player_bar_visibility`; close hides under background playback; `welcome_or_release_notes` after 700 ms; `check_auth_on_startup` 500 ms delay.
- **Demo hooks exposed by MainWindow** (for parity): `select_tab`, `search`, `activate_first_result`, `open_category_for_demo`, `open_all_moods_for_demo`, `history_menu_for_demo`, `activate_first_home_row`, `pick_chart_country_for_demo`, `scroll_visible_page`, `show_login`, `go_back`, `show_uploads_tab`, `card_menus`, `new_playlist_dialog`, `slow_swipe`, `show_stream_info`, `show_download_popover`, `open_playlist_for_demo`, `set_cover_on_visible_playlist`, `sift_visible_playlist`, `press_play_on_visible_playlist`, `press_radio_on_visible_artist`, `open_artist_for_demo`, `open_discography_for_demo`, `open_upload_artist`, `open_uploads`, `open_downloads`, `expand_player`, `toggle_player`, `refresh_current`, `start_search`, `show_sheet_page`, `search_entry_for_demo`, `download_tracks`, `open_upload_picker`, `show_queue`, `ui`, `library_page`, `visualizers`, `lyrics_views`, `player_bar`.

---

## 7. Demo harness (`MIXTAPES_DEMO_*`) — full env table

`MIXTAPES_DEMO=1` required; demo runs: `NON_UNIQUE` application, no session restore/save unless `MIXTAPES_DEMO_SESSION=1`, scrobbling & Discord muted (unless `MIXTAPES_DEMO_PRESENCE=1`), staging uses `DemoResolver` for ids `demo:<n>` (wraps real resolver), tracks are `Track{video_id:"demo:N", title, artist}`; default sources: first 3 audio files found under system Music dir (opus/mp3/m4a/flac/ogg/wav, depth≤3), fallback `https://download.samplelib.com/mp3/sample-15s.mp3`; URL sources title=last path segment artist="demo stream"; file sources title=file stem, artist=parent folder name.

| Var | Format / default | Behaviour |
|---|---|---|
| `MIXTAPES_DEMO` | `1` required | enables demo harness |
| `MIXTAPES_DEMO_URI` | comma list of paths/URIs; default local audio files | stage queue tracks (one per entry) |
| `MIXTAPES_DEMO_VIDEO` | comma ids | append real YouTube tracks (title `YouTube {id}`, artist `resolved by yt-dlp`, thumb ytimg hqdefault) so yt-dlp resolution runs |
| `MIXTAPES_DEMO_AUTOPLAY` | `1` | toggle play 3 s after install |
| `MIXTAPES_DEMO_SILENT` | `1` | fakesink audio (real pace, no sound) — consumed by audio/demo setup |
| `MIXTAPES_DEMO_SESSION` | `1` | allow queue restore/save in demo |
| `MIXTAPES_DEMO_PRESENCE` | any set | unmute scrobbler/Discord in demo |
| `MIXTAPES_DEMO_SNAPSHOT` | path prefix | write `prefix-1.png` at 2.5 s and `prefix-2.png` at `SNAPSHOT_AT` (default 11 000 ms) via GSK renderer; login snapshot suffix `-login` |
| `MIXTAPES_DEMO_SNAPSHOT_AT` | ms, default 11000 | second snapshot delay |
| `MIXTAPES_DEMO_WIDTH` | px | set default window width (with height) at start; under 500 → phone layout |
| `MIXTAPES_DEMO_HEIGHT` | px, default 700 | default window height |
| `MIXTAPES_DEMO_QUIT` | ms | quit app after delay |
| `MIXTAPES_DEMO_TAB` | `home`/`library`/`search` | select tab immediately |
| `MIXTAPES_DEMO_SEARCH` | text | call `window.search(text)` after 300 ms |
| `MIXTAPES_DEMO_ACTIVATE` | `1` | activate first playable search result at 5 s |
| `MIXTAPES_DEMO_HOME_PLAY` | ms (default 8000) | play first playable Home row |
| `MIXTAPES_DEMO_SCROLL` | `ms[,px|title]` (defaults 8000/800 or 3000/"600") | scroll visible page by px or to heading label (first occurrence); two handlers exist (6000 window scroll and steps) |
| `MIXTAPES_DEMO_EXPAND` | `1` or ms (default 5000) | present window and expand player/sheet |
| `MIXTAPES_DEMO_QUEUE` | `1` | open sidebar 600 ms in |
| `MIXTAPES_DEMO_SHEET_PAGE` | `ms,name` (default 12000,"queue") | show expanded-player page player/queue/lyrics |
| `MIXTAPES_DEMO_CLEAR_AT` | ms (default 20000) | `player.clear_queue()` |
| `MIXTAPES_DEMO_BACK` | ms (default 9000) | press back |
| `MIXTAPES_DEMO_NEXT_AT` | ms | `player.next()` at ms |
| `MIXTAPES_DEMO_EDIT_AT` | ms | append copy of first queued track at ms |
| `MIXTAPES_DEMO_NEXT_EVERY` | ms (default 3000) | after 10 s, skip every N ms (profiling) |
| `MIXTAPES_DEMO_SEEK` | `secs[,ms]` (default ms 7000) | seek at ms |
| `MIXTAPES_DEMO_SCRUB` | `ms[,secs]` (default 12000,4) | seek every 50 ms between 0:40 and 2:00 |
| `MIXTAPES_DEMO_TOGGLE` | ms (default 8000) | after delay open/close (toggle) player once per second |
| `MIXTAPES_DEMO_RESIZE` | ms (default 8000) | after delay flip window 1040↔420 px every 1 s |
| `MIXTAPES_DEMO_RESIZE_SWEEP` | `ms[,secs]` (default 10000,4) | animate width 760..1100 by 6 px/frame, log lyric centre errors per frame |
| `MIXTAPES_DEMO_FLING` | `ms[,px_per_s[,secs[,class]]]` (10000,3000,5) | steadily scroll largest mapped scroller (or class) |
| `MIXTAPES_DEMO_CLICK` | `ms,text[,tab]` (default 6000) | click mapped button whose tooltip/label equals text, optionally switch tab |
| `MIXTAPES_DEMO_STEPS` | `"ms:step;..."` (ms default 3000) | timed steps: `tab=name`, `type=text` (start_search+set text), `esc`, `hide`, `show`, `minimize`, `state`, `expand`, `queue`, `next`, `results=tab` (ToggleGroup active name), `like-row`, `playlist=id`, `album=id[,mode]`, `list=id|local[,mode]`, `click=label`, `action=name` (activate page action on Play button), `bottom`, `queue-scroll=px`, `queue-remove=index`, `snap=name` |
| `MIXTAPES_DEMO_LOCAL` | `ms[,open]` (default 2500) | create local playlist "Road Trip" with staged tracks, like first, refresh local, show library; `,open` opens it 1.2 s later |
| `MIXTAPES_DEMO_NEW_PLAYLIST` | ms (default 3000) | open New Playlist dialog |
| `MIXTAPES_DEMO_PLAYLIST` | id | open playlist/album page at 1.5 s |
| `MIXTAPES_DEMO_PLAYLIST_PLAY` | `1` | press Play on that page at 6 s |
| `MIXTAPES_DEMO_DISCOGRAPHY` | id | open discography grid at 1.5 s |
| `MIXTAPES_DEMO_ARTIST` | id | open artist page at 1.5 s |
| `MIXTAPES_DEMO_ARTIST_RADIO` | `1` | press artist radio at 6 s |
| `MIXTAPES_DEMO_SIFT` | `text,sort` | filter/sort visible playlist at 9 s |
| `MIXTAPES_DEMO_SET_COVER` | path | set visible playlist's cover at 6 s |
| `MIXTAPES_DEMO_HISTORY` | ms (default 4000) | open listening history |
| `MIXTAPES_DEMO_HISTORY_MENU` | ms (default 9000) | log visible history row menu extras |
| `MIXTAPES_DEMO_CHANNEL` | ms (default 4000) | open own channel |
| `MIXTAPES_DEMO_CATEGORY` | ms (default 6000) | open first Explore category |
| `MIXTAPES_DEMO_ALL_MOODS` | ms (default 6000) | open Explore all moods |
| `MIXTAPES_DEMO_CHARTS_COUNTRY` | `code[,ms]` (ms default 7000) | pick chart country |
| `MIXTAPES_DEMO_LOGIN` | `1` | show login at 1.5 s; snapshot login window at 7.5 s if prefix |
| `MIXTAPES_DEMO_PREFS` | `ms[,px[,page]]` (3000,0) | open Preferences, optionally page name and scroll |
| `MIXTAPES_DEMO_ONBOARDING` | `ms[,page]` (2000; page account/extras/done) | present wizard (optionally pushed page) |
| `MIXTAPES_DEMO_WHATS_NEW` | ms (default 2000) | present release notes |
| `MIXTAPES_DEMO_STREAM_INFO` | ms (default 9000) | present Stream Info dialog |
| `MIXTAPES_DEMO_DOWNLOAD` | `[title|]ids` | queue downloads at 2.5 s |
| `MIXTAPES_DEMO_DOWNLOADS` | any set | open Downloads page at 1.5 s |
| `MIXTAPES_DEMO_DL_POPOVER` | ms (default 6000) | open download popover |
| `MIXTAPES_DEMO_DELETE_DOWNLOAD` | id | `downloads.delete(id)` at 4 s |
| `MIXTAPES_DEMO_UPLOADS_TAB` | ms (default 4000) | show library uploads tab |
| `MIXTAPES_DEMO_UPLOADS` | ms (default 2500) | open Uploaded Songs page |
| `MIXTAPES_DEMO_UPLOAD_ARTIST` | `id[,name]` | open uploaded artist page at 4 s |
| `MIXTAPES_DEMO_SWIPE` | `ms[,covers]` (8000,1) | slow carousel swipe |
| `MIXTAPES_DEMO_LYRICS_PICKER` | ms (default 10000) | exercise lyrics picker, switch source, reopen; `_KEEP=1` holds open |
| `MIXTAPES_DEMO_LYRICS_PICKER_KEEP` | any set | with picker demo, step 3 keeps picker open |
| `MIXTAPES_DEMO_CARD_MENUS` | ms (default 6000) | log library card menu labels |
| `MIXTAPES_DEMO_FRAMES` | any set | log frame pacing each second (frames, worst_ms, slow>25ms) + frame phase busy times |
| `MIXTAPES_DEMO_PHASES` | any set | log frame-clock phases >40 ms after 1.5 s |
| `MIXTAPES_DEMO_CLASSES` | any set | with TOGGLE/NEXT_EVERY/RESIZE: dump widget classes/state trees |
| `MIXTAPES_DEMO_COUNT` | ms (default 15000) | log widget counts per subtree ≥150 |
| `MIXTAPES_DEMO_SAMPLE` | `path,ms[,from]` (40000,0) Linux x86_64/aarch64 | sample GTK thread at 1 kHz from `from` ms, dump samples/maps at ms and quit |
| `MIXTAPES_DEMO_WATCHDOG` | ms (default 200) | SIGUSR2 when GTK thread stalls >ms |

Additional non-demo env: `MIXTAPES_MUSIC_DIR` (music dir override), `MIXTAPES_LANGUAGE` (force i18n catalog, e.g. `en_XA`). Demo install also stages queue twice (bug/duplicate call in `install` — currently calls `stage_tracks` twice; harmless same tracks). `demo::install` called after window creation; snapshots call `window.present()` first.

---

## 8. GPUI rewrite notes (mapping guidance)

- **State**: replace `PlayerState` GObject with a GPUI `Entity<PlayerViewModel>` (or `Model`) exposing same fields + event channels (`track-error`, `queue-started`, `notice`, `seeked`); UI subscribes via cx. Queue rows can be plain `Vec<Track>` + active index instead of ListStore; `QueueEntry`/`MediaObject`/`TrackObject` disappear (GPUI virtualized lists read from `Vec`).
- **Executor**: replace `glib::spawn_future_local`, `glib::idle_add_local_once`, `glib::timeout_add_local(_once)`, `glib::timeout_add_seconds_local` with GPUI `cx.spawn`/`cx.background_spawn` + `cx.on_next_frame`/timers. `Player` methods that currently call `glib::spawn_future_local` should take a small executor abstraction or return futures; audio thread can keep its own loop (replace glib MainContext with std/tokio loop or keep glib only inside audio if acceptable — targeting no gtk/glib, use `pollster`/tokio + GStreamer bus polling thread + timer).
- **Net**: `NetHandle` is already UI-agnostic; `Online` needs de-glibbing (probe future + listener callbacks + timer driven by UI). `player.rs`'s `glib::filename_to_uri` → `url::Url::from_file_path`. `downloads` timestamp → `chrono`/`time` or std. `net/history` seed → std SystemTime/rand. `i18n::languages` → system locale crate or static list; `qqmusic` base64 → base64 crate (already dependency via other crate?).
- **Images**: `CoverImage`/`load_texture` return GPUI `Image`/`Arc<Image>`; keep disk cache, URL fallback chain, 2× size request, `forget_texture`, `retry_failed`, local covers; `SquarePaintable` replaced by square-fitted image. Cover effects (`cover_effects`) stay; feed decoded `image::RgbImage` paths into GPUI images.
- **Appearance**: generate equivalent theme values from `appearance.rs` + `color_utils.rs` (reuse color math verbatim) as GPUI Theme/colors: base palette adapts dark/light + accent overrides + blurred background layer (`cover-bg-active` concept), tinted surface mixes, `playing_fg`, `blur_sidebar_bg`, `visualizer_bar`, panel/toggle colors. Keep exact constants from §2.1.
- **Layout/breakpoints**: replicate 750 px sidebar collapse, 500 px compact (bottom sheet player, bottom view switcher bar, hidden sidebar, compact sizes), cover view 735 px lyrics collapse and short-landscape media query; mobile sheet drag/snap behaviors; sheet stack drag physics; carousel rules (0.5 page, settle, 800 ms user input, 600 ms gesture gap, preload 5, max 31 pages).
- **Fonts/sizes**: Adwaita Sans 11 pt @96 dpi (fallback Cantarell/Noto CJK); replicate explicit radii/spacings from §2.1; keep CSS-derived metrics (player bar 48 cover/12 padding, song row 56/44, cards 150/130 clamp 110..190, etc.).
- **Menus/dialogs**: implement context-menu sections in same order/actions, all dialogs/popovers listed §2.21, toast system, recent searches popover, like long-press popover, lyrics picker pages, download/upload progress popovers.
- **Demo parity**: expose the same `MIXTAPES_DEMO_*` behavior via a harness module (without GTK): stage tracks/DemoResolver, timed actions/scrolling/snapshots (GPUI screenshot if available), and debug logging/dump hooks. Non-GTK test hooks can be simplified where GTK-specific (widget class dumps, GSK snapshot, GTK-thread sampling/watchdog) but keep all behavioral triggers (timers, navigation, playback, downloads, preferences, onboarding, release notes, lyrics picker, swipe, shell steps) for parity.
