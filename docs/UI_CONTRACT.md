# GPUI UI contract (shared between root and pages)

Everything is on branch `gpui` in `/home/star/mixtapes`. **Do not run cargo build/check** — CI runs on push.

## Foundation already in the repo

- `src/core.rs`: `CoreRef = Rc<Core>` with fields
  `player: Rc<Player>`, `hub: Entity<PlayerHub>`, `net: NetHandle`, `paths: Paths`, `online: Rc<Online>`,
  `downloads: Arc<Downloads>`, `lyrics: Lyrics`, `local: Arc<LocalLibrary>`, `scrobbler: Arc<Scrobbler>`,
  `discord: Discord`, `cover: CoverCache`, `demo: Option<Demo>`.
  - `core.player` methods take `&self`: `play_tracks(tracks, start_index, shuffle, source: Option<QueueSource>, infinite: bool)`,
    `play_tracks_around_current(...)`, `stage_tracks`, `add_to_queue(tracks, play_next)`, `remove_from_queue(i)`,
    `move_queue_item(from,to)->bool`, `clear_queue()`, `play_queue_index(i)`, `next()`, `previous()`,
    `toggle_play()`, `play()`, `pause()`, `stop()`, `seek(secs)`, `set_volume(0..1)`, `set_mute(bool)`, `toggle_shuffle()`,
    `set_shuffle(bool)`, `set_repeat(RepeatMode)`, `toggle_play`, `start_radio(video_id: Option<String>, playlist_id: Option<String>, seed_name: &str)`,
    `play_link(video_id, playlist_id)`, `set_like_status(VideoId, LikeStatus)`, `rate(VideoId, LikeStatus, Option<Track>)`,
    `current_track() -> Option<Track>`, `queue_tracks() -> Vec<Track>`, `repeat_mode() -> RepeatMode`, `bounds() -> Bounds`,
    `pull_visualizer_bands() -> Option<Vec<f32>>`, `queue_source_id()`, `queue_is_infinite()`, `extend_queue(tracks)`,
    `offline_changed()`, `set_history_mode`, `set_keep_session`, `set_download_liked`, `set_normalize_volume`, `refresh_track_metadata`.
  - `core.player.state() -> &PlayerState`: plain struct getters/setters `status()/set_status`, `position()/set_position`,
    `duration()/set_duration`, `title()/set_title(String)`, `artist()/set_artist(String)`, `thumbnail_url()`,
    `video_id()`, `source_video_id()`, `like_status()` (String "LIKE"/"DISLIKE"/"INDIFFERENT"), `live()`, `volume()`,
    `muted()`, `shuffle()`, `repeat()`, `current_index() -> i32`, `queue_length() -> u32`,
    `queue_duration() -> u32`, `queue_source_title() -> String`, `authenticated() -> bool`, `account_name()`,
    `account_handle()`, `account_photo_url()`, `is_playing_id(&str) -> bool`.
  - `core.hub: Entity<PlayerHub>`; subscribe with:
    `cx.subscribe_in(&core.hub, window, |this, _hub, event: &PlayerEvent, window, cx| { cx.notify(); })`
    `PlayerEvent::{Status, Position, Track, Volume, Modes, Queue, Auth, QueueStarted, Notice(String), Seeked(f64), TrackError{video_id,title,message}}`.
    Read the player directly from `this.core.player`.
- `src/ui/theme.rs`: `AppTheme` via `crate::ui::theme::theme(cx)` (or `theme_for(cx)`). Fields:
  `dark: bool, window_bg, view_bg, header_bg, sidebar_bg, card_bg, card_hover, popover_bg, fg, dim_fg, border,
  accent, accent_hover, accent_fg, accent_text, danger, danger_fg, warning, success, hover, selected,
  playing_bg, playing_fg, ring: Hsla`, `blurred: Option<PathBuf>`, `blur_active: bool`, `tinted: bool`.
  Use `theme.card_bg` for cards/tiles, `theme.fg` text, `theme.dim_fg` secondary text, `theme.accent` fill,
  `theme.accent_text` links/playing text, `theme.playing_bg` + `theme.playing_fg` for the playing row.
- `src/ui/cover.rs`: `core.cover` (`CoverCache`) and
  `cover_art(&core.cover, url: &str, video_id: &str, size_px: f32, radius_px: f32, placeholder_bg: Hsla, placeholder_fg: Hsla) -> AnyElement`
  (or `cover_art_themed(&core.cover, url, video_id, size, radius, cx)`). It triggers async loading itself and refreshes windows when done.
  Also `core.cover.forget(url)`, `core.cover.retry_failed()`, `core.cover.preload(url, Some(size))`.
- `src/ui/components.rs`: `icon(IconName, size, color) -> Icon`, `icon_button(id, IconName, size, color, tooltip, on_click) -> Button`,
  `pill_button(id, label, Option<IconName>, &theme, on_click) -> Button`,
  `secondary_pill(id, Option<label>, Option<IconName>, &theme, on_click) -> Button`,
  `danger_button(id, label, &theme, on_click)`, `spinner(&theme)`, `section_title(text, &theme)`, `muted(text, size, &theme)`,
  `explicit_badge(&theme)`, `like_icon(LikeStatus) -> IconName`, `like_color(LikeStatus, &theme)`, `transport_icon(bool) -> IconName`,
  `status_block(IconName, title, description, &theme, Option<AnyElement>) -> Div`, `hairline(&theme)`, `chip(label, &theme)`,
  `hover_surface(id, &theme) -> Stateful<Div>`, constants `ROW_RADIUS/CARD_RADIUS/HEADER_HEIGHT/PLAYER_BAR_HEIGHT`.
- `src/ui/mod.rs`: `format_time(f64) -> String`, `format_total_duration(u32) -> String`, `format_count(u64) -> String`,
  `format_track_time(Option<u32>) -> String`, `high_res_url(url, Option<u32>)`.
- Icons: `use gpui_kit::assets::IconName;` — full Lucide set (`Play`, `Pause`, `SkipForward`, `SkipBack`, `Shuffle`, `Repeat`,
  `Repeat1`, `Volume2`, `Volume1`, `VolumeX`, `Heart`, `ThumbsDown`, `Ellipsis`, `EllipsisVertical`, `ListMusic`, `ListPlus`, `Search`,
  `House`, `Compass`, `Library`, `Settings`, `Download`, `Upload`, `Trash2`, `Plus`, `X`, `Check`, `ChevronLeft`, `ChevronRight`,
  `ChevronDown`, `ChevronUp`, `Star`, `LoaderCircle`, `RefreshCw`, `ExternalLink`, `GripVertical`, `ArrowUp`, `ArrowDown`,
  `TrendingUp`, `TrendingDown`, `Minus`, `Clock`, `Disc3`, `Music`, `Mic2`, `WifiOff`, `Info`, `TriangleAlert`, `Folder`,
  `Eye`, `EyeOff`, `CircleUser`, `LogIn`, `LogOut`, `Copy`, `Link`, `ListEnd`, `Radio`, `Pencil`, `Image`, `Sparkles`,
  `Maximize2`, `Minimize2`, `ArrowLeft`, `ArrowRight`, `CircleCheck`, `CircleAlert`, `Coffee`, `Github`, `Languages`,
  `Captions`, `AudioLines`, `SlidersHorizontal`, `Expand`, `Shrink`, `PanelRight`, `PanelRightClose`, `Play`, `Pause`).
  Verify a name against `~/.cargo/registry/src/*/gpui-kit-assets-1.2.0/assets/icons/<kebab>.svg` before using it.
- GPUI API cheat sheet: `docs/GPUI_API.md`. Backend API reference: `docs/BACKEND_API.md`. Feature spec: `docs/UI_SPEC.md`.

## AppRoot (`src/ui/root.rs`) API pages can call

`Entity<AppRoot>` is passed to every page as `root`. Navigate with:
```rust
self.root.update(cx, |root, cx| root.navigate(req, cx));
```
Root methods (all take `&mut self, cx: &mut Context<AppRoot>` unless noted):
```rust
pub fn navigate(&mut self, req: NavRequest, cx: &mut Context<Self>);
pub fn open_playlist(&mut self, id: String, title: String, thumb: Option<String>, album: bool, cx: &mut Context<Self>);
pub fn open_artist(&mut self, id: Option<String>, name: String, cx: &mut Context<Self>);   // id None resolves from playing track
pub fn open_history(&mut self, cx: &mut Context<Self>);
pub fn open_downloads(&mut self, cx: &mut Context<Self>);
pub fn open_uploads(&mut self, cx: &mut Context<Self>);
pub fn open_upload_artist(&mut self, browse_id: String, name: String, cx: &mut Context<Self>);
pub fn open_discography(&mut self, channel_id: String, title: String, browse_id: Option<String>, params: Option<String>, initial: Vec<MediaItem>, cx: &mut Context<Self>);
pub fn open_category(&mut self, title: String, params: String, cx: &mut Context<Self>);
pub fn open_all_moods(&mut self, title: String, items: Vec<crate::net::explore::Category>, cx: &mut Context<Self>);
pub fn open_link(&mut self, text: &str, cx: &mut Context<Self>);       // handles YouTube URLs
pub fn toast(&mut self, message: impl Into<String>, cx: &mut Context<Self>);
pub fn select_tab(&mut self, tab: Tab, cx: &mut Context<Self>);
pub fn show_queue(&mut self, show: bool, cx: &mut Context<Self>);
pub fn set_expanded(&mut self, expanded: bool, cx: &mut Context<Self>);
pub fn go_back(&mut self, cx: &mut Context<Self>);
pub fn refresh_current(&mut self, cx: &mut Context<Self>);
pub fn refresh_library(&mut self, cx: &mut Context<Self>);
pub fn refresh_library_card(&mut self, playlist_id: &str, cx: &mut Context<Self>);
pub fn on_signed_in(&mut self, cx: &mut Context<Self>);
pub fn sign_out(&mut self, cx: &mut Context<Self>);
pub fn open_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>);
pub fn open_login(&mut self, window: &mut Window, cx: &mut Context<Self>);
pub fn pick_uploads(&mut self, window: &mut Window, cx: &mut Context<Self>);
```
`NavRequest` (in `src/ui/root.rs`, derive Clone, Debug):
```rust
pub enum NavRequest {
    Playlist { id: String, title: String, thumb: Option<String> },
    Album { id: String, title: String, thumb: Option<String> },
    Artist { id: Option<String>, name: String },
    Category { title: String, params: String },
    AllMoods { title: String, items: Vec<crate::net::explore::Category> },
    Search { query: String },
    Discography { channel_id: String, title: String, browse_id: Option<String>, params: Option<String>, initial: Vec<MediaItem> },
}
```
`Tab` (in root): `Tab::{Home, Library, Explore}`.

Dialogs in `src/ui/dialogs.rs` (implemented by the dialogs subagent; root/pages may call):
```rust
pub fn open_preferences(core: CoreRef, root: Entity<AppRoot>, window: &mut Window, cx: &mut App);
pub fn open_login(core: CoreRef, root: Entity<AppRoot>, window: &mut Window, cx: &mut App);
pub fn open_onboarding(core: CoreRef, root: Entity<AppRoot>, window: &mut Window, cx: &mut App);
pub fn open_release_notes(core: CoreRef, window: &mut Window, cx: &mut App);
pub fn open_shortcuts(window: &mut Window, cx: &mut App);
pub fn open_about(core: CoreRef, window: &mut Window, cx: &mut App);
pub fn open_stream_info(core: &CoreRef, window: &mut Window, cx: &mut App);
pub fn open_add_to_playlist(core: CoreRef, root: Entity<AppRoot>, tracks: Vec<Track>, window: &mut Window, cx: &mut App);
pub fn open_edit_playlist(core: CoreRef, root: Entity<AppRoot>, page: Entity<PlaylistPage>, window: &mut Window, cx: &mut App);
pub fn open_create_playlist(core: CoreRef, root: Entity<AppRoot>, window: &mut Window, cx: &mut App);
pub fn open_crop(image_path: PathBuf, window: &mut Window, cx: &mut App, on_done: impl Fn(PathBuf) + 'static); // for cover edit
pub fn confirm(window: &mut Window, cx: &mut App, title: &str, body: &str, ok_label: &str, destructive: bool, on_ok: impl Fn(&mut Window, &mut App) + 'static);
```
Pages that need a dialog may assume these exist; until the dialogs subagent lands, keep calls behind these signatures.

## Page modules and required constructors/methods

Every page struct is a GPUI entity implementing `Render`; it stores `core: CoreRef`, `root: Entity<AppRoot>`.
Constructors take `cx: &mut Context<Self>` and do not require `Window` (create input states lazily in handlers only if needed; most pages use root search bar for filtering).

- `src/ui/pages/home.rs`:
  ```rust
  pub struct HomePage;
  impl HomePage {
      pub fn new(core: CoreRef, root: Entity<AppRoot>, cx: &mut Context<Self>) -> Self;
      pub fn refresh(&mut self, cx: &mut Context<Self>);
  }
  impl Render for HomePage
  ```
- `src/ui/pages/explore.rs`:
  ```rust
  pub struct ExplorePage;
  impl ExplorePage {
      pub fn new(core: CoreRef, root: Entity<AppRoot>, cx: &mut Context<Self>) -> Self;
      pub fn show_explore(&mut self, cx: &mut Context<Self>);
      pub fn show_results(&mut self, query: &str, cx: &mut Context<Self>);
      pub fn refresh(&mut self, cx: &mut Context<Self>);
  }
  ```
- `src/ui/pages/library.rs`:
  ```rust
  pub struct LibraryPage;
  impl LibraryPage {
      pub fn new(core: CoreRef, root: Entity<AppRoot>, cx: &mut Context<Self>) -> Self;
      pub fn set_filter(&mut self, text: &str, cx: &mut Context<Self>);
      pub fn refresh(&mut self, cx: &mut Context<Self>);   // reload from cache + network
      pub fn apply_offline_state(&mut self, cx: &mut Context<Self>);
      pub fn invalidate_card(&mut self, playlist_id: &str, cx: &mut Context<Self>);
  }
  ```
- `src/ui/pages/playlist.rs`:
  ```rust
  #[derive(Clone, Debug)]
  pub enum VirtualSource { Downloads, Uploads, UploadArtist { browse_id: String, name: String } }
  pub struct PlaylistPage;
  impl PlaylistPage {
      pub fn new_playlist(core: CoreRef, root: Entity<AppRoot>, id: String, title: String, thumb: Option<String>, album: bool, cx: &mut Context<Self>) -> Self;
      pub fn new_virtual(core: CoreRef, root: Entity<AppRoot>, source: VirtualSource, cx: &mut Context<Self>) -> Self;
      pub fn title(&self) -> &str;                 // header title handover
      pub fn set_filter(&mut self, text: &str, cx: &mut Context<Self>);
      pub fn refresh(&mut self, cx: &mut Context<Self>);
      pub fn reload(&mut self, cx: &mut Context<Self>);
      pub fn reload_downloads(&mut self, cx: &mut Context<Self>);
  }
  ```
- `src/ui/pages/artist.rs`:
  ```rust
  pub struct ArtistPage;
  impl ArtistPage {
      pub fn new(core: CoreRef, root: Entity<AppRoot>, channel_id: Option<String>, name: Option<String>, cx: &mut Context<Self>) -> Self;
      pub fn refresh(&mut self, cx: &mut Context<Self>);
  }
  ```
- `src/ui/pages/discography.rs`: `DiscographyPage::new(core, root, channel_id: String, title: String, browse_id: Option<String>, params: Option<String>, initial: Vec<MediaItem>, cx)`, `set_filter`, `refresh`.
- `src/ui/pages/category.rs`: `CategoryPage::new(core, root, title: String, params: String, cx)`, `refresh`.
- `src/ui/pages/all_moods.rs`: `AllMoodsPage::new(core, root, title: String, items: Vec<Category>, cx)`, `set_filter`.
- `src/ui/pages/history.rs`: `HistoryPage::new(core, root, cx)`, `set_filter`, `refresh`.

`src/ui/pages/mod.rs` declares all page modules and re-exports the page types:
```rust
pub mod all_moods; pub mod artist; pub mod category; pub mod discography; pub mod history; pub mod home; pub mod library; pub mod playlist; pub mod explore;
```

For user-facing text use `tr!` / `trn!` macros where practical (plain English is fine if a translation would be obvious).
Keep performance sane: use `overflow_y_scroll()` + `.id(...)` for scroll areas; for lists > 100 rows prefer `uniform_list` or `v_virtual_list`; smaller lists can use `.children(...)`.
A page's render must not mutate entities or call `cx.new`; do async work in `cx.spawn` / `cx.spawn_in` tasks started from constructors or event handlers, and check `this.update(cx, ...)` results.
