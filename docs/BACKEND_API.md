# Backend API reference for GPUI UI implementers
Source of truth: current `gpui` branch. Signatures below are copied from source. Nothing here requires GTK except where explicitly marked **GTK-bound** (needs porting/replacing for GPUI).
## 0. Calling conventions
- There is **no `NetClient` type**. The network stack is `NetHandle` (tokio runtime + shared `Arc<YtMusic>` + stream resolver + caches + PO tokens) plus free async endpoint functions in `crate::net::*` that take `&dyn Browse` or `Arc<dyn Browse>`.
- `Browse` is implemented by `ytmusicapi::YTMusicClient` and by `Arc<T> for T: Browse + ?Sized`.
- `NetHandle::spawn` runs a future on the tokio runtime and returns a `tokio::task::JoinHandle<T>`. Await it from the UI executor (`cx.spawn` in GPUI). Keep/cancel via `JoinHandle::abort()`; an un-awaited handle detaches in tokio.
- `net.client().api() -> Arc<YTMusicClient>` is the normal `Browse` source. For localized display labels, `client.localized_api() -> Option<Arc<YTMusicClient>>`.
```rust
// Inside a GPUI entity method (self.net: NetHandle, cx: &mut Context<Self>)
let api = self.net.client().api();                 // Arc<YTMusicClient>: Browse
let handle = self.net.spawn(async move {
    crate::net::search::search(&*api, "query", None).await
});                                                 // JoinHandle<Result<SearchResults, NetError>>
cx.spawn(async move |this, cx| {
    let result = handle.await;                      // Result<Result<_, NetError>, JoinError>
    let _ = this.update(cx, |this, cx| { /* apply result, cx.notify() */ });
}).detach();
// Functions taking Arc<dyn Browse>:
let api: std::sync::Arc<dyn crate::net::browse::Browse> = self.net.client().api();
let handle = self.net.spawn(crate::net::library::library_playlists(api));
```
Startup order used by the app (replicate in GPUI bootstrap):
`let paths = Paths::discover();`
`offline::init(&paths); twins::init(&paths); loudness::init(&paths);`
`let net = NetHandle::new(rt.handle().clone(), &paths)?;`
`let (downloads, download_events) = Downloads::new(paths.clone(), net.clone(), lyrics.clone());`
`let local = LocalLibrary::open(&paths); let lyrics = Lyrics::new(&paths, net.client().http().clone(), net.client().clone());`
`let scrobbler = Scrobbler::start(&paths, rt.handle());` `let discord = Discord::new(discord::enabled_pref(&paths.read_prefs()));`
`let online = Online::new(net.clone(), paths.clone());` (GTK-bound today)
`let (audio, audio_events) = audio::spawn()?;` (needs `gst::init()` first)
---
## 1. `src/model.rs`
All types are `Send + Sync`, serde-serializable unless noted.
```rust
pub struct VideoId(pub String);
impl VideoId { pub fn as_str(&self) -> &str; }             // + Display
pub struct Person { pub name: String, pub id: Option<String> }
pub struct Named  { pub name: String, pub id: Option<String> }
pub enum LikeStatus { Like, Dislike, Indifferent }         // default Indifferent; serde UPPERCASE
impl LikeStatus {
    pub fn parse(value: &str) -> Self;
    pub fn as_str(self) -> &'static str;                   // "LIKE"/"DISLIKE"/"INDIFFERENT"
}
pub struct Track {
    pub video_id: VideoId, pub title: String,
    pub artist: String,                // joined display string
    pub artists: Vec<Person>, pub album: Option<Named>, pub thumb: Option<String>, pub duration_seconds: Option<u32>,
    pub like_status: LikeStatus,
    pub video_type: Option<String>,    // MUSIC_VIDEO_TYPE_ATV / OMV / UGC / ...
    pub entity_id: Option<String>,     // set for upload-locker tracks
    pub is_explicit: bool, pub is_live: bool,
    pub set_video_id: Option<String>,  // playlist item id for remove/move
    pub is_available: bool,            // default true
    pub track_number: Option<u32>,
}
impl Track {
    pub fn is_episode(&self) -> bool; pub fn is_upload(&self) -> bool; pub fn as_audio_version(&self, twin: Track) -> Track;
    pub fn may_have_audio_version(&self) -> bool;
}
pub enum PlaybackStatus { Stopped, Loading, Playing, Paused }  // Default Stopped (glib::Enum)
pub enum RepeatMode { Off, Track, All }                         // Default Off (glib::Enum)
pub struct StreamInfo {
    pub uri: String, pub format_id: Option<String>, pub protocol: Option<String>, pub ext: Option<String>,
    pub acodec: Option<String>, pub title: Option<String>, pub uploader: Option<String>,
    pub thumbnail: Option<String>, pub is_local: bool, pub from_cache: bool,
}
pub enum ItemKind { Song, Video, Album, Playlist, Artist }      // serde lowercase
impl ItemKind {
    pub fn icon(self) -> &'static str;
    pub fn is_playable(self) -> bool;                           // Song | Video
}
pub struct MediaItem {
    pub kind: ItemKind, pub id: String, pub title: String, pub artists: Vec<Person>, pub album: Option<Named>,
    pub thumb: Option<String>, pub year: Option<String>,
    pub item_type: Option<String>,      // "Album" | "Single" | "EP" | "Podcast" | "Episode" | "Profile"
    pub explicit: bool, pub is_live: bool, pub duration_seconds: Option<u32>, pub views: Option<String>,
    pub count: Option<String>, pub subscribers: Option<String>, pub description: Option<String>,
    pub playlist_id: Option<String>,    // OLAK playlist behind an album card
    pub like_status: Option<LikeStatus>,
}
impl MediaItem {
    pub fn artists_text(&self) -> String; pub fn kind_icon(&self) -> &'static str; pub fn kind_word(&self) -> String;
    pub fn shown_title(&self) -> String;
    pub fn duration_text(&self) -> Option<String>;   // "3:45" / "1:59:59", None if live
    pub fn detail(&self) -> String; pub fn from_track(track: &Track) -> Self;
    pub fn to_track(&self) -> Option<Track>;         // None for collections/empty id
}
pub const AUDIO_VIDEO_TYPE: &str = "MUSIC_VIDEO_TYPE_ATV";
pub const EPISODE_VIDEO_TYPE: &str = "MUSIC_VIDEO_TYPE_PODCAST_EPISODE";
pub struct HttpAuth { pub cookie: String, pub user_agent: String, pub authorization: Option<String> }
```
`PlaybackStatus`/`RepeatMode` derive `glib::Enum` today (`#[enum_type(name = "MxPlaybackStatus")]`, `MxRepeatMode`); drop those attributes in the GPUI port if glib is removed.
---
## 2. `src/queue.rs`
Pure data; no UI or network dependencies.
```rust
pub const PREVIOUS_RESTART_THRESHOLD: f64 = 5.0;
pub enum Step { Load(usize), Restart, Stop, Extend, Stay }
pub struct Bounds { pub can_next: bool, pub can_previous: bool }
pub struct QueueSnapshot {
    pub tracks: Vec<Track>, pub original: Option<Vec<Track>>, pub current: Option<usize>, pub shuffle: bool,
    pub repeat: String,               // "off" | "track" | "all"
    pub source_id: Option<String>, pub source_title: String, pub infinite: bool,
}
pub struct QueueSource { pub id: String, pub title: String }
impl QueueSource {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self;
    pub fn shelf(title: &str) -> Option<Self>;   // id = "shelf:{title}"; None for blank
}
impl From<String> for QueueSource; impl From<&str> for QueueSource;
pub struct Queue; // Default
impl Queue {
    pub fn tracks(&self) -> &[Track]; pub fn track_at(&self, index: usize) -> Option<&Track>;
    pub fn current(&self) -> Option<usize>; pub fn current_track(&self) -> Option<&Track>; pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool; pub fn shuffle(&self) -> bool; pub fn repeat(&self) -> RepeatMode;
    pub fn source_id(&self) -> Option<&str>; pub fn source_title(&self) -> &str; pub fn is_infinite(&self) -> bool;
    pub fn bounds(&self, position: f64) -> Bounds;
    pub fn armable_next(&self) -> Option<usize>;      // index to pre-resolve for gapless
    pub fn advance(&mut self) -> Step; pub fn finished(&mut self) -> Step; pub fn back(&mut self, position: f64) -> Step;
    pub fn jump(&mut self, index: usize) -> Step; pub fn failed_current(&mut self) -> Step;
    pub fn adopt(&mut self, index: usize) -> Option<&Track>; pub fn snapshot(&self) -> QueueSnapshot;
    pub fn restore(&mut self, snapshot: QueueSnapshot);
    pub fn replace(&mut self, tracks: Vec<Track>, start_index: usize, shuffle: bool, source: Option<QueueSource>, infinite: bool) -> Step;
    pub fn replace_around_current(&mut self, mut tracks: Vec<Track>, start_index: usize, source: Option<QueueSource>, infinite: bool) -> Step;
    pub fn stage(&mut self, tracks: Vec<Track>, start_index: usize); pub fn clear(&mut self);
    pub fn insert(&mut self, tracks: Vec<Track>, play_next: bool) -> Step; pub fn append(&mut self, tracks: Vec<Track>);
    pub fn clear_current(&mut self); pub fn remove(&mut self, index: usize) -> Step;
    pub fn move_item(&mut self, from: usize, to: usize) -> bool;
    pub fn adopt_source(&mut self, source_id: String, infinite: bool); pub fn set_repeat(&mut self, mode: RepeatMode);
    pub fn set_shuffle(&mut self, on: bool) -> bool; pub fn toggle_shuffle(&mut self) -> bool;
    pub fn swap_current(&mut self, previous: &VideoId, replacement: Track) -> bool;
    pub fn swap_at(&mut self, index: usize, previous: &VideoId, replacement: Track) -> bool;
    pub fn refine_current(&mut self, refined: &Track) -> bool; pub fn refresh_metadata(&mut self, fresh: &Track) -> bool;
    pub fn set_like_status(&mut self, video_id: &VideoId, status: LikeStatus);
}
```
`Step` semantics: `Load(i)` play index i; `Restart` replay current from 0; `Stop` stop and clear current; `Extend` radio needs more tracks (fetch then keep playing); `Stay` queue changed, current playback unchanged.
---
## 3. `src/paths.rs` and on-disk locations
```rust
pub const MUSIC_FOLDER_PREF: &str = "download_folder";
pub struct Paths {
    pub data_dir: PathBuf,          // $XDG_DATA_HOME/muse
    pub cache_dir: PathBuf,         // $XDG_CACHE_HOME/muse
    pub stream_cache_dir: PathBuf,  // <cache>/streams
    pub auth_file: PathBuf,         // <data>/headers_auth.json
    pub prefs_file: PathBuf,        // <data>/prefs.json
    pub config_file: PathBuf,       // <data>/config.json
}
impl Paths {
    pub fn discover() -> Self;
    #[cfg(test)] pub fn for_tests(root: &Path) -> Self;
    pub fn music_dir(&self) -> PathBuf;  // MIXTAPES_MUSIC_DIR / prefs "download_folder" / ~/Music/Mixtapes
    pub fn playlist_cover_path(&self, title: &str) -> Option<PathBuf>;
    pub fn local_playlist_cover(&self, title: &str) -> Option<PathBuf>; pub fn read_prefs(&self) -> Map<String, Value>;
    pub fn read_config(&self) -> Map<String, Value>; pub fn update_prefs(&self, apply: impl FnOnce(&mut Map<String, Value>));
    // update_prefs merges the closure into prefs.json (blocking file write)
}
pub fn sanitize_filename(name: &str) -> String;
```
`Paths::discover` uses `glib::user_data_dir()/muse`, `glib::user_cache_dir()/muse`; GPUI port should replace glib dirs with `dirs` equivalents while keeping the same `muse` folder names and `prefs.json` compatibility.
Prefs keys read/written by backend (all in `prefs.json` unless noted):
- `download_folder`, `download_format` (`opus` default), `download_folder_structure` (`artist_album` default), `use_songs_subdir`
- `force_offline`, `prefer_song_versions`, `normalize_volume`, `account_page_id`
- `library_sort`, `recent_searches`, `login_skipped`, `onboarding_done`
- `history_mode`, `restore_queue`, `download_liked`
- lyrics: `lyrics_provider_order`, `lyrics_providers_disabled`, `lyrics_match_mode`, `lyrics_second_line`, `lyrics_line_sweep`, `lyrics_font_scale`, `lyrics_active_scale`, `lyrics_effects`
- scrobbler: `scrobble_enabled`, `scrobble_now_playing`
- discord: `discord_rpc_enabled`, `discord_rpc_status_display`, `discord_rpc_small_icon_enabled`, `discord_rpc_hide_pause_enabled`
- appearance (GTK): `blurred_background`, `dynamic_accent`, `tinted_background`
Files/dirs:
- `data_dir`: `prefs.json`, `config.json`, `headers_auth.json`, `local.db` (LocalLibrary), `cache.db` (album track counts), `playlist_cache/` (one JSON per playlist), `library_cache.json` (GTK library page), `session.json`, `scrobbler.json`, `scrobble_queue.json`, `lyrics_offsets.json`, `my_lyrics/<video_id>.lrc`
- `cache_dir`: `streams/<video_id>.json` (stream URI cache, 5 h TTL, max 500), `lyrics/<video_id>.json`, `audio_twins.json`, `loudness.json`, `botguard_snapshot.bin`, `covers/` (cover image cache), `thumbs/` + `covers_blurred/` (cover effects), `mpris/` (art jpgs), `playlist_recents.json`, `local_covers/<video_id>.jpg`, `downloads/` (in-progress), `ytdlp-cookies-*.txt` (transient)
- `music_dir()`: downloads (`Artist/Album/Title.ext` etc.), `Playlists/<title>.jpg` mirrored covers + `.jpg.url` sidecar, `Playlists/<title>.m3u8` mirrors.
---
## 4. Network layer: `src/net/`
### 4.1 `net/mod.rs` — `NetHandle`
```rust
#[derive(Clone)]
pub struct NetHandle;
impl NetHandle {
    pub fn new(rt: tokio::runtime::Handle, paths: &Paths) -> anyhow::Result<Self>;
    pub fn spawn<F>(&self, fut: F) -> tokio::task::JoinHandle<F::Output>
    where F: Future + Send + 'static, F::Output: Send + 'static;
    pub fn with_resolver(mut self, resolver: Arc<dyn StreamResolver>) -> Self; pub fn client(&self) -> &Arc<YtMusic>;
    pub fn resolver(&self) -> &Arc<dyn StreamResolver>; pub fn tokens(&self) -> &Arc<potoken::PoTokens>;
    pub fn caches(&self) -> &Arc<Caches>;
}
```
`NetHandle::new` creates `YtMusic`, builds `YtDLpResolver` + `PlayerEndpointResolver` (wraps yt-dlp fallback), warms visitor data in background, creates `Caches`, and watches auth state (clears cached library playlists when signed out).
### 4.2 `net/ytmusic.rs` — session, auth, ratings
```rust
pub enum NetError {
    Transport(reqwest::Error), Api(ytmusicapi::Error), Http { status: u16, message: String },
    Unauthenticated, InvalidAuth(String), Message(String), Io(std::io::Error), Json(serde_json::Error),
}
impl NetError { pub fn status(&self) -> Option<u16>; }
pub struct AccountInfo { pub name: String, pub handle: Option<String>, pub photo_url: Option<String> }
pub struct Account {
    pub name: String, pub byline: Option<String>, pub handle: Option<String>,
    pub photo_url: Option<String>, pub page_id: Option<String>, pub selected: bool,
}
pub enum AuthState { Anonymous, Unverified, Authenticated(AccountInfo), Invalid(String) }
impl AuthState {
    pub fn is_authenticated(&self) -> bool; pub fn has_session(&self) -> bool;
}
pub const CHANNEL_PREF: &str = "account_page_id";
pub struct YtMusic;
impl YtMusic {
    pub fn new(paths: &Paths) -> anyhow::Result<Arc<Self>>;
    pub fn http(&self) -> &reqwest::Client;                 // plain HTTP (covers, providers)
    pub fn api(&self) -> Arc<YTMusicClient>;                // current-session Browse client
    pub fn localized_api(&self) -> Option<Arc<YTMusicClient>>; // None in English
    pub fn auth_state(&self) -> AuthState; pub fn subscribe_auth(&self) -> tokio::sync::watch::Receiver<AuthState>;
    pub fn is_authenticated(&self) -> bool; pub fn media_auth(&self) -> Option<HttpAuth>;
    pub fn browser_headers(&self) -> Option<BTreeMap<String, String>>;
    pub async fn validate(&self) -> Result<AuthState, NetError>;
    pub async fn login(&self, input: &str) -> Result<AccountInfo, NetError>; pub async fn logout(&self);
    pub fn channel(&self) -> Option<String>;
    pub async fn set_channel(&self, page_id: Option<String>) -> Result<AuthState, NetError>;
    pub async fn accounts(&self) -> Result<Vec<Account>, NetError>;
    pub fn known_like_status(&self, video_id: &str) -> Option<LikeStatus>;
    pub fn set_known_like_status(&self, video_id: &str, like_status: LikeStatus);
    pub async fn rate_song(&self, video_id: &str, status: LikeStatus) -> Result<(), NetError>;
    pub async fn post(&self, endpoint: &str, body: Value) -> Result<Value, NetError>;
    pub async fn account_info(&self) -> Result<Option<AccountInfo>, NetError>;
}
pub fn parse_accounts(resp: &Value) -> Vec<Account>;
pub fn normalize_headers(raw: BTreeMap<String, String>) -> BTreeMap<String, String>;
```
`login` accepts a `browser.json` path, JSON object string, or `Key: Value` header block containing a Cookie header. `logout` deletes `headers_auth.json`.
### 4.3 `net/browse.rs` — transport seam & paging
```rust
pub type Response<'a> = Pin<Box<dyn Future<Output = Result<Value, NetError>> + Send + 'a>>;
pub trait Browse: Send + Sync { fn post<'a>(&'a self, endpoint: &'a str, body: Value) -> Response<'a>; }
impl<T: Browse + ?Sized> Browse for std::sync::Arc<T>;
impl Browse for ytmusicapi::YTMusicClient;
pub const MAX_PAGES: usize = 100;
pub struct Paged<T> { pub items: Vec<T>, pub error: Option<NetError> }
impl<T> Paged<T> { pub fn strict(self) -> Result<Vec<T>, NetError>; }
pub struct Continuation<'a>;
impl<'a> Continuation<'a> {
    pub fn browse(api: &'a dyn Browse, token: Option<String>) -> Self;
    pub fn query(api: &'a dyn Browse, endpoint: &str, body: Value, token: Option<String>) -> Self;
    pub fn limit(mut self, rows: usize) -> Self; pub fn pages(mut self, pages: usize) -> Self;
    pub async fn collect<T>(mut self, mut parse: impl FnMut(&[&Value]) -> Vec<T>) -> Paged<T>;
}
```
Test-only: `Fixtures::open/dir` and `Recorder::new` implement `Browse` for fixture tests.
### 4.4 `net/search.rs`
```rust
pub enum SearchFilter { Songs, Videos, Albums, Artists, Playlists, CommunityPlaylists, FeaturedPlaylists }
pub struct SearchResults {
    pub top_result: Option<MediaItem>, pub items: Vec<MediaItem>, pub more: Vec<(SearchFilter, String)>,
}
impl SearchResults { pub fn more_for(&self, filter: SearchFilter) -> Option<String>; }
pub async fn search(client: &dyn Browse, query: &str, filter: Option<SearchFilter>) -> Result<SearchResults, NetError>;
pub async fn search_more(client: &dyn Browse, query: &str, filter: SearchFilter, token: &str) -> Result<SearchResults, NetError>;
pub async fn search_all(client: Arc<dyn Browse>, query: String) -> Result<SearchResults, NetError>;
pub fn parse_search_response(response: &Value, filter_kind: Option<ItemKind>) -> SearchResults;
```
`search_all` runs the unfiltered search plus every filter concurrently and merges/dedups.
### 4.5 `net/explore.rs`
```rust
pub struct Category { pub title: String, pub params: String }
pub struct ExploreFeed {
    pub new_releases: Vec<MediaItem>, pub new_videos: Vec<MediaItem>, pub trending: Vec<MediaItem>, pub moods_and_genres: Vec<Category>,
}
pub enum Trend { Up, Down, Neutral }
pub struct ChartArtist { pub item: MediaItem, pub rank: Option<String>, pub trend: Trend }
pub struct Charts {
    pub countries: Vec<String>, pub videos: Vec<MediaItem>, pub daily: Vec<MediaItem>,
    pub weekly: Vec<MediaItem>, pub genres: Vec<MediaItem>, pub artists: Vec<ChartArtist>,
}
pub struct ExploreData {
    pub feed: ExploreFeed, pub for_you: Vec<Category>, pub moods: Vec<Category>, pub genres: Vec<Category>, pub charts: Option<Charts>,
}
pub struct CategorySection {
    pub title: String,           // English stable key
    pub shown_title: Option<String>, // localized display title when labels client used
    pub items: Vec<MediaItem>,
}
pub const PODCASTS_KEY: &str = "podcasts";
pub async fn load_explore(api: Arc<dyn Browse>, labels: Option<Arc<dyn Browse>>, country: String) -> Result<ExploreData, NetError>;
pub async fn get_explore(api: &dyn Browse) -> Result<ExploreFeed, NetError>;
pub async fn get_mood_categories(api: &dyn Browse) -> Result<Vec<(String, Vec<Category>)>, NetError>;
pub async fn get_charts(api: &dyn Browse, country: &str) -> Result<Charts, NetError>;
pub async fn get_category_page(api: &dyn Browse, params: &str) -> Result<Vec<CategorySection>, NetError>;
pub async fn get_localized_category_page(api: &dyn Browse, labels: &dyn Browse, params: &str) -> Result<Vec<CategorySection>, NetError>;
pub fn section(sections: &[(String, Vec<Category>)], name: &str) -> Vec<Category>;
pub fn parse_explore(response: &Value) -> ExploreFeed;
pub fn parse_mood_categories(response: &Value) -> Vec<(String, Vec<Category>)>;
pub fn parse_charts(response: &Value, country: &str) -> Charts;
pub fn parse_category_page(response: &Value) -> Vec<CategorySection>;
pub async fn get_podcasts_page(api: &dyn Browse) -> Result<Vec<CategorySection>, NetError>;
pub fn country_options(codes: &[String]) -> Vec<(String, String)>;
```
### 4.6 `net/home.rs` and `net/local_feed.rs`
```rust
pub struct HomeSection {
    pub title: String, pub items: Vec<MediaItem>, pub strapline_thumb: Option<String>, pub strapline: Option<String>,
    pub local_title: Option<String>, pub local_strapline: Option<String>,
}
impl HomeSection {
    pub fn shown_title(&self) -> String; pub fn shown_strapline(&self) -> Option<String>;
}
pub enum Bucket { Library, ListenAgain, Discover, Forgotten }
pub const BUCKETS: [Bucket; 4] = [Bucket::Library, Bucket::ListenAgain, Bucket::Discover, Bucket::Forgotten];
pub async fn get_localized_home(api: Arc<dyn Browse>, labels: Option<Arc<dyn Browse>>, limit: usize) -> Result<Vec<HomeSection>, NetError>;
pub async fn get_home(api: Arc<dyn Browse>, limit: usize) -> Result<Vec<HomeSection>, NetError>;
pub fn parse_home(response: &Value) -> Vec<HomeSection>; pub fn is_long_listens(title: &str) -> bool;
pub fn classify_section(title: &str) -> Option<Bucket>; pub fn section_icon(title: &str) -> Option<&'static str>;
pub fn arrange(sections: Vec<HomeSection>) -> (Vec<MediaItem>, Vec<HomeSection>); // (dial items, remaining shelves)
// net/local_feed.rs (signed-out home from local.db)
pub const QUICK_PICKS_TITLE: &str = tr_noop!("Quick picks");
pub const LISTEN_AGAIN_TITLE: &str = tr_noop!("Listen again");
pub struct Signals { pub recent: Vec<Track>, pub seeds: Vec<Track>, pub artists: Vec<Person> }
impl Signals {
    pub fn read(local: &LocalLibrary) -> Self; pub fn is_empty(&self) -> bool;
}
pub async fn build(api: Arc<dyn Browse>, signals: Signals) -> Vec<HomeSection>;
pub async fn quick_picks(api: Arc<dyn Browse>, seed_ids: Vec<String>) -> Option<HomeSection>;
pub fn quick_pick_seeds(sections: &[HomeSection]) -> Option<Vec<String>>;
pub fn merge(local: Vec<HomeSection>, remote: Vec<HomeSection>) -> Vec<HomeSection>;
```
### 4.7 `net/history.rs`
```rust
pub struct HistoryEntry { pub track: Track, pub played: String, pub feedback_token: Option<String> }
pub async fn get_history(api: Arc<dyn Browse>) -> Result<Vec<HistoryEntry>, NetError>;
pub fn parse_history(response: &Value) -> Vec<HistoryEntry>;
pub async fn remove_history_items(api: &dyn Browse, tokens: Vec<String>) -> Result<(), NetError>;
pub async fn record_play(api: &dyn Browse, http: &reqwest::Client, auth: Option<&HttpAuth>, video_id: &str) -> Result<Track, NetError>;
pub fn cached_history(store: &Store) -> Vec<HistoryEntry>; pub fn cache_history(store: &Store, entries: &[HistoryEntry]);
pub fn forget_cached(store: &Store, video_id: &str); pub fn prepend_cached(store: &Store, track: &Track);
```
Also `impl From<&HistoryEntry> for CachedPlay`, `impl From<CachedPlay> for HistoryEntry`. History cache JSON lives in the downloads `Store` (`history_cache` table/field).
### 4.8 `net/artist.rs`
```rust
pub struct CardSection { pub browse_id: Option<String>, pub params: Option<String>, pub results: Vec<MediaItem> }
pub struct SongSection { pub browse_id: Option<String>, pub results: Vec<Track> }
pub struct ArtistData {
    pub name: String, pub description: Option<String>, pub views: Option<String>,
    pub channel_id: Option<String>, pub shuffle_id: Option<String>, pub radio_id: Option<String>,
    pub subscribers: Option<String>, pub monthly_listeners: Option<String>, pub subscribed: bool,
    pub thumbnails: Vec<String>, pub banner: Vec<String>, pub is_channel: bool,
    pub songs: Option<SongSection>, pub albums: Option<CardSection>, pub singles: Option<CardSection>,
    pub videos: Option<CardSection>, pub playlists: Option<CardSection>,
    pub featured_on: Option<CardSection>, pub related: Option<CardSection>,
}
pub async fn get_artist(api: Arc<dyn Browse>, channel_id: &str) -> Result<ArtistData, NetError>;
pub fn newest_first(items: &mut [MediaItem]);
pub async fn channel_of_video(api: &dyn Browse, video_id: &str) -> Result<Option<(String, String)>, NetError>;
pub async fn resolve_handle(api: &dyn Browse, handle: &str) -> Result<Option<String>, NetError>;
pub async fn subscribe(api: &dyn Browse, channel_id: &str) -> Result<(), NetError>;
pub async fn unsubscribe(api: &dyn Browse, channel_id: &str) -> Result<(), NetError>;
```
### 4.9 `net/playlists.rs`
```rust
pub struct PlaylistDetails {
    pub id: String, pub title: String, pub description: String, pub privacy: Option<String>,
    pub thumbnails: Vec<String>, pub author: Vec<Person>, pub collaborators: Option<String>,
    pub year: Option<String>, pub duration: Option<String>, pub duration_seconds: Option<u32>,
    pub track_count: Option<u32>, pub tracks: Vec<Track>, pub audio_playlist_id: Option<String>,
    pub album_type: Option<String>, pub like_status: LikeStatus,
}
impl PlaylistDetails { pub fn library_card(&self, page_id: &str) -> MediaItem; }
pub struct WatchPlaylist { pub tracks: Vec<WatchTrack>, pub playlist_id: Option<String> }
impl WatchPlaylist { pub fn apply_known_audio_versions(&mut self); }
pub const LIKED_TITLE: &str = tr_noop!("Your Likes");
pub const LIKED_DESCRIPTION: &str = tr_noop!("Your liked songs from YouTube Music.");
pub fn saved_id(playlist_id: &str) -> &str; pub fn is_savable(page_id: &str) -> bool;
pub async fn get_playlist(api: &dyn Browse, playlist_id: &str, limit: Option<usize>) -> Result<PlaylistDetails, NetError>;
pub fn is_podcast(id: &str) -> bool;
pub async fn get_podcast(api: &dyn Browse, show_id: &str, limit: Option<usize>) -> Result<PlaylistDetails, NetError>;
pub async fn get_album(api: &dyn Browse, browse_id: &str) -> Result<PlaylistDetails, NetError>;
pub async fn get_upload_album(api: &dyn Browse, browse_id: &str) -> Result<PlaylistDetails, NetError>;
pub async fn get_upload_songs(api: &dyn Browse) -> Result<Vec<Track>, NetError>;
pub async fn get_watch_playlist(api: &dyn Browse, video_id: Option<&str>, playlist_id: Option<&str>, limit: usize, radio: bool) -> Result<WatchPlaylist, NetError>;
pub async fn radio_tracks(api: &dyn Browse, video_id: Option<&str>, playlist_id: Option<&str>) -> Result<WatchPlaylist, NetError>;
pub async fn find_audio_version(api: &dyn Browse, video_id: &str) -> Result<Option<Track>, NetError>;
pub fn apply_known_audio_versions(tracks: &mut [Track]) -> usize;
pub async fn learn_audio_versions(api: &dyn Browse, tracks: &[Track]) -> usize;
pub async fn get_album_browse_id(http: &reqwest::Client, auth: Option<&HttpAuth>, audio_playlist_id: &str) -> Result<Option<String>, NetError>;
pub async fn rate_playlist(api: &dyn Browse, playlist_id: &str, rating: LikeStatus) -> Result<(), NetError>;
pub async fn edit_playlist(api: &dyn Browse, playlist_id: &str, title: Option<&str>, description: Option<&str>, privacy: Option<&str>) -> Result<(), NetError>;
pub async fn remove_playlist_items(api: &dyn Browse, playlist_id: &str, items: &[(String, String)]) -> Result<(), NetError>;
pub async fn move_playlist_items(api: &dyn Browse, playlist_id: &str, moved: &[String], next: Option<&str>) -> Result<(), NetError>;
pub async fn tracks_already_in(api: &dyn Browse, playlist_id: &str, video_ids: &[String]) -> Result<Vec<String>, NetError>;
pub async fn add_playlist_items(api: &dyn Browse, playlist_id: &str, video_ids: Vec<String>, swap_to_audio: Option<bool>, allow_duplicates: bool) -> Result<(), NetError>;
pub async fn create_playlist(api: &dyn Browse, title: &str, description: &str, privacy: &str) -> Result<String, NetError>;
pub async fn await_playlist(api: &dyn Browse, playlist_id: &str) -> bool;
pub async fn set_playlist_thumbnail(api: &dyn Browse, http: &reqwest::Client, headers: &BTreeMap<String, String>, playlist_id: &str, image: &Path) -> Result<(), NetError>;
pub async fn delete_playlist(api: &dyn Browse, playlist_id: &str) -> Result<(), NetError>;
pub async fn fetch_library_ids(api: Arc<dyn Browse>) -> Result<(LibraryIds, Vec<MediaItem>), NetError>;
pub fn library_ids_of(playlists: &[MediaItem], albums: &[MediaItem]) -> LibraryIds;
pub fn editable_playlists(playlists: &[MediaItem], account_name: Option<&str>) -> Vec<MediaItem>;
pub fn is_own_playlist(details: &PlaylistDetails, playlist_id: &str, account_name: Option<&str>) -> bool;
pub fn owns_playlist(playlist_id: &str, author: Option<&str>, collaborators: Option<&str>, account_name: Option<&str>) -> bool;
pub async fn playlist_added_dates(api: &dyn Browse, playlist_id: &str) -> Result<SortMetric, NetError>;
pub async fn playlist_view_counts(http: &reqwest::Client, auth: Option<&HttpAuth>, playlist_id: &str) -> Result<SortMetric, NetError>;
pub async fn raw_parse_channel_content(api: &dyn Browse, browse_id: &str, params: Option<&str>) -> Result<Vec<MediaItem>, NetError>;
pub async fn raw_parse_playlist(api: &dyn Browse, browse_id: &str) -> Result<(Option<String>, Vec<MediaItem>), NetError>;
pub async fn artist_albums(api: &dyn Browse, channel_id: &str, params: Option<&str>, limit: Option<usize>) -> Result<Vec<MediaItem>, NetError>;
pub async fn channel_grid_as_visitor(http: &reqwest::Client, channel_id: &str, section: &str) -> Result<Vec<MediaItem>, NetError>;
pub fn track_search_text(track: &Track) -> (String, String, String); // (title, artist, album) lowercased
```
`privacy` values for create/edit: `"PUBLIC" | "PRIVATE" | "UNLISTED"`. `remove_playlist_items` takes `(video_id, set_video_id)` pairs.
### 4.10 `net/items.rs` (response parsers, pure)
```rust
pub const MRLIR: &str = "musicResponsiveListItemRenderer";
pub const MTRIR: &str = "musicTwoRowItemRenderer";
pub const MMRLIR: &str = "musicMultiRowListItemRenderer";
pub const DOT_SEPARATOR: &str = " \u{2022} ";
pub const THUMBNAIL_RENDERER: &str = "/thumbnailRenderer/musicThumbnailRenderer/thumbnail/thumbnails";
pub const THUMBNAILS: &str = "/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails";
pub struct SongRuns { pub artists: Vec<Person>, pub album: Option<Named>, pub year: Option<String>, pub views: Option<String>, pub duration: Option<String> }
pub struct WatchTrack { pub track: Track, pub counterpart: Option<Track> }
pub fn str_at<'a>(node: &'a Value, pointer: &str) -> Option<&'a str>;
pub fn owned_at(node: &Value, pointer: &str) -> Option<String>;
pub fn array_at<'a>(node: &'a Value, pointer: &str) -> &'a [Value];
pub fn walk_key<'a>(root: &'a Value, key: &str) -> Vec<&'a Value>; pub fn library_sections(response: &Value) -> &[Value];
pub fn continuation_token_for_rows(response: &Value, row_keys: &[&str]) -> Option<String>;
pub fn item_continuation_token(entry: &Value) -> Option<String>; pub fn next_continuation(node: &Value) -> Option<String>;
pub fn last_thumbnail_url(thumbs: &[Value]) -> Option<String>;
pub fn thumbnails_at(node: &Value, pointer: &str) -> Vec<String>; pub fn runs_text(runs: &[Value]) -> String;
pub fn parse_spoken_duration(text: &str) -> Option<u32>; pub fn parse_episode_card(data: &Value) -> Option<MediaItem>;
pub fn parse_duration(text: &str) -> Option<u32>; pub fn parse_like_status(service: &Value) -> LikeStatus;
pub fn parse_song_runs(runs: &[Value]) -> SongRuns; pub fn parse_song_runs_after_type(runs: &[Value]) -> SongRuns;
pub fn parse_artists_runs(runs: &[Value]) -> Vec<Person>; pub fn is_live(data: &Value) -> bool;
pub fn parse_playlist_item(data: &Value, is_album: bool, is_collaborative: bool) -> Option<Track>;
pub fn parse_playlist_items<'a>(contents: impl IntoIterator<Item = &'a Value>, is_album: bool, is_collaborative: bool) -> Vec<Track>;
pub fn history_feedback_token(data: &Value) -> Option<String>; pub fn parse_uploaded_item(data: &Value) -> Option<Track>;
pub fn parse_uploaded_items<'a>(contents: impl IntoIterator<Item = &'a Value>) -> Vec<Track>;
pub fn parse_watch_track(data: &Value) -> Option<Track>;
pub fn parse_watch_playlist<'a>(results: impl IntoIterator<Item = &'a Value>) -> Vec<WatchTrack>;
pub fn is_year(text: &str) -> bool; pub fn parse_mixed_item(entry: &Value, section_title: &str) -> Option<MediaItem>;
pub fn parse_album_card(data: &Value) -> MediaItem; pub fn parse_video_card(data: &Value) -> Option<MediaItem>;
pub fn parse_song_card(data: &Value, section_title: &str) -> Option<MediaItem>;
pub fn parse_playlist_card(data: &Value) -> Option<MediaItem>; pub fn parse_artist_card(data: &Value) -> Option<MediaItem>;
pub fn parse_song_row(data: &Value, section_title: &str) -> Option<MediaItem>;
pub fn with_playable_kind(mut item: MediaItem, video_type: Option<&str>, section_title: &str) -> Option<MediaItem>;
pub fn detect_kind(video_type: Option<&str>, thumb: Option<&str>, section_title: &str, item: &MediaItem) -> Option<ItemKind>;
pub fn parse_channel_item(raw: &Value) -> Option<MediaItem>;
```
### 4.11 `net/library.rs`, `net/cache.rs`, `net/links.rs`, `net/covers.rs`
```rust
// library.rs
pub async fn library_playlists(api: Arc<dyn Browse>) -> Result<Vec<MediaItem>, NetError>;
pub async fn library_albums(api: Arc<dyn Browse>) -> Result<Vec<MediaItem>, NetError>;
pub async fn library_subscriptions(api: Arc<dyn Browse>) -> Result<Vec<MediaItem>, NetError>;
pub async fn upload_albums(api: Arc<dyn Browse>) -> Result<Vec<MediaItem>, NetError>;
pub async fn upload_artists(api: Arc<dyn Browse>) -> Result<Vec<MediaItem>, NetError>;
// cache.rs
pub struct LibraryIds { pub playlists: HashSet<String>, pub albums: HashSet<String> }
impl LibraryIds { pub fn contains(&self, id: &str) -> bool; }
pub type SortMetric = HashMap<String, i64>;
pub struct Caches;
impl Caches {
    pub fn new(paths: &Paths) -> Self;
    pub fn release_kind(track_count: u32) -> &'static str;            // "Single" / "EP" / "Album"
    pub fn release_kind_for(&self, album_id: &str) -> Option<&'static str>;
    pub fn set_album_track_count(&self, album_id: &str, track_count: u32); pub fn disk(&self) -> &PlaylistDiskCache;
    pub fn cached_tracks(&self, playlist_id: &str) -> Option<Vec<Track>>;
    pub fn set_cached_tracks(&self, playlist_id: &str, tracks: Vec<Track>);
    pub fn drop_cached_tracks(&self, playlist_id: &str);
    pub fn sort_metric(&self, kind: &str, browse_id: &str) -> Option<SortMetric>;
    pub fn set_sort_metric(&self, kind: &str, browse_id: &str, metric: SortMetric);
    pub fn drop_sort_metrics(&self, browse_id: &str); pub fn library_ids(&self) -> Option<LibraryIds>;
    pub fn set_library_ids(&self, ids: LibraryIds); pub fn mark_library(&self, ids: &[String], album: bool, saved: bool);
    pub fn clear_library_ids(&self); pub fn library_playlists(&self) -> Vec<MediaItem>;
    pub fn set_library_playlists(&self, playlists: Vec<MediaItem>); pub fn is_subscribed(&self, channel_id: &str) -> bool;
    pub fn set_subscribed(&self, channel_id: &str, subscribed: bool);
    pub fn add_subscriptions(&self, ids: impl IntoIterator<Item = String>);
}
pub struct CachedMeta {
    pub description: String, pub year: Option<String>, pub privacy: Option<String>,
    pub author_raw: Vec<Person>, pub collaborators: Option<String>, pub thumbnails: Vec<String>,
    pub duration_seconds: Option<u32>, pub audio_playlist_id: Option<String>, pub album_type: Option<String>,
}
pub struct CachedPlaylist {
    pub playlist_id: String, pub title: String, pub author: String, pub track_count: Option<u32>,
    pub last_synced: String, pub tracks: Vec<Track>, pub meta: CachedMeta,
}
pub struct PlaylistDiskCache;
impl PlaylistDiskCache {
    pub fn new(paths: &Paths) -> Self; pub fn get(&self, playlist_id: &str) -> Option<CachedPlaylist>;
    pub fn has_tracks(&self, playlist_id: &str) -> bool; pub fn put(&self, entry: &CachedPlaylist);
    pub fn invalidate(&self, playlist_id: &str); pub fn dir(&self) -> &Path;
}
// links.rs
pub enum Link {
    Song { video_id: String, playlist_id: Option<String> },
    Playlist(String), Album(String), Artist(String),
}
pub const SCHEME: &str = "mixtapes";
pub fn is_youtube_url(text: &str) -> bool; pub fn parse(text: &str) -> Option<Link>;
pub async fn resolve(api: &dyn Browse, text: &str) -> Result<Option<Link>, NetError>;
// covers.rs
pub async fn save_playlist_cover(http: reqwest::Client, auth: Option<HttpAuth>, path: PathBuf, url: String) -> bool;
pub async fn mark_mirror(path: &Path, url: &str);
```
### 4.12 `net/stream.rs`, `net/player_endpoint.rs`, `net/potoken.rs`
```rust
// stream.rs
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub enum ResolveError { Unavailable(String), Tool(String), Io(std::io::Error), Json(serde_json::Error) }
pub trait StreamResolver: Send + Sync {
    fn resolve(&self, video_id: VideoId, auth: Option<HttpAuth>) -> BoxFuture<'_, Result<StreamInfo, ResolveError>>;
    fn invalidate(&self, video_id: &VideoId) -> BoxFuture<'_, ()>;
}
pub struct YtDlpResolver;
impl YtDlpResolver { pub fn new(paths: &Paths, tokens: Arc<crate::net::potoken::PoTokens>) -> Self; }
pub struct DemoResolver;
impl DemoResolver { pub fn new(inner: Arc<dyn StreamResolver>, uris: HashMap<String, String>) -> Self; }
pub struct StreamCache;
impl StreamCache {
    pub fn new(dir: PathBuf) -> Self; pub async fn get(&self, video_id: &VideoId) -> Option<String>;
    pub async fn put(&self, video_id: &VideoId, url: &str); pub async fn invalidate(&self, video_id: &VideoId);
}
pub async fn write_netscape_cookies(dir: &Path, cookie_header: &str) -> std::io::Result<PathBuf>;
pub fn helper_command(program: impl AsRef<std::ffi::OsStr>) -> tokio::process::Command;
pub fn find_executable(name: &str) -> Option<PathBuf>;
// player_endpoint.rs (wraps yt-dlp fallback; native VISIONOS player endpoint, ~0.2s, probes URL)
pub struct PlayerEndpointResolver;
impl PlayerEndpointResolver {
    pub fn new(paths: &Paths, fallback: Arc<dyn StreamResolver>) -> Self; pub async fn warm(&self);
}
impl StreamResolver for PlayerEndpointResolver;
// potoken.rs (not compiled on Windows; potoken_cli.rs provides same surface)
pub struct PoTokens;
impl PoTokens {
    pub fn new(paths: &Paths) -> Self; pub async fn for_video(&self, video_id: &str) -> Option<String>;
}
pub fn extractor_arg(token: &str) -> String;
```
### 4.13 `net/twins.rs`, `net/loudness.rs`, `net/offline.rs`, `net/online.rs`, `net/uploads.rs`
```rust
// twins.rs — music video <-> song version mapping
pub const PREF: &str = "prefer_song_versions";
pub fn set_search_client(client: Arc<dyn Browse>); pub fn search_client() -> Option<Arc<dyn Browse>>;
pub fn init(paths: &Paths); pub fn enabled() -> bool; pub fn set_enabled(on: bool);
pub fn known(video_id: &str) -> Option<Option<Track>>; // Some(Some(twin)), Some(None)=none known, None=unasked
pub fn preferred_id(video_id: &str) -> String; pub fn remember(video_id: &str, twin: Option<Track>);
pub fn other_ids(video_id: &str) -> Vec<String>; pub fn save();
// loudness.rs — volume normalization gain from YouTube loudnessDb
pub const PREF: &str = "normalize_volume";
pub fn init(paths: &Paths); pub fn known(video_id: &str) -> bool; pub fn set_enabled(on: bool);
pub fn remember(video_id: &str, loudness_db: f64);
pub fn gain(video_id: &str) -> f64;   // 1.0 if disabled/unknown; 10^(-clamp(db,0,20)/20)
// offline.rs — process-wide network seal
pub const PREF: &str = "force_offline";
pub const REFUSAL: &str = "offline mode is on";
pub fn init(paths: &Paths); pub fn sealed() -> bool;
pub fn set_sealed(on: bool);
pub fn check() -> Result<(), NetError>;
pub fn client_builder() -> reqwest::ClientBuilder; // DNS resolver refuses while sealed
// online.rs — GTK thread connectivity monitor (Rc/glib; port to GPUI)
pub struct Online;
impl Online {
    pub fn new(net: NetHandle, paths: Paths) -> Rc<Self>;
    pub fn add_listener(&self, listener: impl Fn(bool) + 'static); // runs on GTK thread
    pub fn is_online(self: &Rc<Self>) -> bool;                     // kicks background probe if stale
    pub fn probe_now(self: &Rc<Self>, callback: Option<Waiter>); pub fn invalidate(&self);
}
// probe: TCP connect music.youtube.com:443, 5s timeout, 15s freshness; reads force_offline pref (10s TTL)
// uploads.rs — YouTube Music upload library
pub const SUPPORTED: [&str; 5] = ["mp3", "m4a", "wma", "flac", "ogg"];
pub async fn upload_song(http: &reqwest::Client, headers: &BTreeMap<String, String>, file: &Path) -> Result<(), NetError>;
pub async fn delete_entity(api: &dyn Browse, entity_id: &str) -> Result<(), NetError>;
pub async fn artist_songs(api: &dyn Browse, browse_id: &str, limit: usize) -> Result<Vec<Track>, NetError>;
```
`upload_song` needs `net.client().browser_headers()` and `net.client().http()`; 300 MB limit. Upload queue UI logic lives in `src/ui/upload_queue.rs` (`UploadQueue` is GTK-bound; reusable rules: one-at-a-time upload, files filtered by `SUPPORTED`, reload uploads tab when queue drains). Note `downloads` does not handle uploads; it only handles offline downloads.
---
## 5. Lyrics: `src/lyrics/`
### 5.1 Service — `lyrics/mod.rs`
```rust
pub const DEFAULT_MATCH_LIMIT: usize = 8;
pub const DEFAULT_MANUAL_SEARCH_LIMIT: usize = 4;
#[derive(Clone)]
pub struct Lyrics;   // Send + Sync + Clone
impl Lyrics {
    pub fn new(paths: &Paths, http: reqwest::Client, ytm: Arc<YtMusic>) -> Self; pub fn own(&self) -> &OwnLyrics;
    pub fn offsets(&self) -> &Offsets; pub fn prefs(&self) -> &LyricsPrefs; pub fn cache(&self) -> &LyricsCache;
    pub fn provider_names() -> [&'static str; 9]; pub async fn get_lyrics(&self, track: &TrackQuery) -> Option<LyricsResult>;
    pub async fn cached_lyrics(&self, track: &TrackQuery) -> Option<LyricsResult>;
    pub fn listed_sources(&self, video_id: &str) -> Vec<(String, LyricsResult)>;
    pub async fn alternatives(&self, video_id: &str) -> Vec<(String, LyricsResult)>;
    pub async fn preferred_source(&self, video_id: &str) -> Option<String>;
    pub async fn set_preferred_source(&self, video_id: &str, source: Option<&str>);
    pub async fn clear_preference(&self, video_id: &str);
    pub async fn fetch_alternatives(&self, track: &TrackQuery, results: async_channel::Sender<Alternative>);
    pub fn provider_supports_matches(source_name: &str) -> bool;
    pub async fn fetch_provider_matches(&self, source_name: &str, track: &TrackQuery, limit: usize) -> Vec<LyricsMatch>;
    pub async fn search_manually(&self, query: &str, artist: Option<&str>, duration: Option<u32>, per_provider: usize) -> Vec<LyricsMatch>;
    pub async fn augment_result(&self, result: LyricsResult, track: &TrackQuery) -> LyricsResult;
    pub async fn choose_match(&self, track: &TrackQuery, source_name: &str, result: LyricsResult) -> LyricsResult;
}
```
Typical UI calls: spawn `lyrics.get_lyrics(&TrackQuery::from(&track))` (cache first, then providers); for picker, `fetch_alternatives` streams `Alternative` over channel; manual search `search_manually`; choosing a match `choose_match` pins source. `get_lyrics` is async because of network/cache IO; `cached_lyrics` is offline/cache-only (still async).
### 5.2 Model — `lyrics/model.rs`
```rust
pub const RANK_WORD: u8 = 3;
pub const RANK_LINE: u8 = 2;
pub const RANK_PLAIN: u8 = 1;
pub struct LyricPart {
    pub start: Option<f64>, pub end: Option<f64>, pub text: String, pub space_after: bool,
}
pub enum Align { End, Start }          // #[serde(other)] Start
pub struct LyricLine {
    pub start: Option<f64>, pub text: String, pub end: Option<f64>,
    pub parts: Vec<LyricPart>, pub bg_text: Option<String>, pub bg: Vec<LyricPart>,
    pub align: Option<Align>, pub translation: Option<String>, pub romanization: Option<String>,
}
impl LyricLine {
    pub fn new(start: Option<f64>, text: impl Into<String>) -> Self; pub fn opposite_voice(&self) -> bool;
    // pub(crate) fn has_romanization(&self) -> bool;
}
pub struct LyricsResult {
    pub lines: Vec<LyricLine>, pub synced: bool, pub source: String, pub user_choice: bool,
}
impl LyricsResult {
    pub fn from_lines(lines: Vec<LyricLine>, source: &str) -> Self; pub fn rank(&self) -> u8;
    pub fn is_word_level(&self) -> bool;
    // pub(crate) fn any_romanization(&self) -> bool;
}
pub fn rank_of(result: Option<&LyricsResult>) -> u8;
pub struct LyricsMatch {
    pub label: String, pub detail: String, pub result: LyricsResult, pub source: Option<String>,
}
pub struct Alternative { pub source: String, pub result: Option<LyricsResult> }
```
`lyrics/chain.rs` types:
```rust
pub struct TrackQuery { pub video_id: String, pub title: String, pub artist: String, pub duration: u32 }
impl TrackQuery {
    pub fn new(video_id: &str, title: Option<&str>, artist: Option<&str>, duration: Option<u32>) -> Self;
}
impl From<&crate::model::Track> for TrackQuery;
pub struct Chain;
impl Chain {
    pub fn new(source: Arc<dyn Source>, prefs: Arc<LyricsPrefs>, cooldowns: Arc<Cooldowns>) -> Self;
    pub fn accept_rank(&self) -> u8; pub fn provider_ready(&self, provider: Provider) -> bool;
    pub async fn fetch_one(&self, provider: Provider, track: &TrackQuery) -> Option<LyricsResult>;
    pub async fn run(&self, track: &TrackQuery) -> Option<LyricsResult>;
    pub async fn augment(&self, mut result: LyricsResult, track: &TrackQuery) -> LyricsResult;
    pub async fn provider_matches(&self, provider: Provider, title: &str, artist: &str, duration: u32, limit: usize) -> Vec<LyricsMatch>;
    pub async fn search_manually(&self, query: &str, artist: &str, duration: u32, per_provider: usize) -> Vec<LyricsMatch>;
}
```
`lyrics/providers/mod.rs`: `Provider` enum (`AppleMusic, BetterLyrics, Unison, BiniLyrics, NetEase, QqMusic, Lrclib, YouTubeCaptions, YouTubeMusic`), `Provider::ALL`, `MATCH_BROWSERS`, `ROMANIZATION_SOURCES`, `name()`, `from_name()`, `native_rank()`, `takes_video_id_only()`, `supports_matches()`; `Request<'a>`, `Fetched<'a>`, `Matched<'a>`, traits `Source`, `Cooldowns`, `HttpError`, `Live`.
### 5.3 Prefs, cache, own lyrics, offsets
```rust
// prefs.rs (backing prefs.json keys above; LyricsPrefs caches by file mtime)
pub const DEFAULT_PROVIDER_ORDER: [&str; 9] = ["Apple Music", "Unison", "BetterLyrics", "BiniLyrics", "QQ Music", "NetEase", "LRCLIB", "YouTube Captions", "YouTube Music"];
pub const MATCH_QUALITY: &str = "quality";
pub const MATCH_STRICT: &str = "strict";
pub const SECOND_LINE_MODES: [&str; 5] = ["off", "auto", "romanization", "translation", "background"];
pub const SECOND_LINE_DEFAULT: &str = "auto";
pub const EFFECTS_LEVELS: [&str; 3] = ["off", "subtle", "full"];
pub const EFFECTS_DEFAULT: &str = "full";
pub const FONT_SCALE_MIN: f64 = 0.5;  pub const FONT_SCALE_MAX: f64 = 1.45; pub const FONT_SCALE_DEFAULT: f64 = 1.0;
pub const ACTIVE_SCALE_MIN: f64 = 1.0; pub const ACTIVE_SCALE_MAX: f64 = 1.3; pub const ACTIVE_SCALE_DEFAULT: f64 = 1.2;
pub struct LyricsPrefs;
impl LyricsPrefs {
    pub fn new(paths: &Paths) -> Self; pub fn invalidate(&self); pub fn full_provider_order(&self) -> Vec<String>;
    pub fn disabled_providers(&self) -> BTreeSet<String>; pub fn provider_order(&self) -> Vec<String>;
    pub fn set_provider_order<S: AsRef<str>>(&self, order: &[S]);
    pub fn set_provider_enabled(&self, name: &str, enabled: bool); pub fn match_mode(&self) -> String;
    pub fn set_match_mode(&self, mode: &str); pub fn second_line_mode(&self) -> String;
    pub fn set_second_line_mode(&self, mode: &str); pub fn ensure_second_line_mode(&self) -> String;
    pub fn line_sweep(&self) -> bool; pub fn set_line_sweep(&self, enabled: bool); pub fn font_scale(&self) -> f64;
    pub fn set_font_scale(&self, value: f64); pub fn active_scale(&self) -> f64; pub fn set_active_scale(&self, value: f64);
    pub fn effects_level(&self) -> String; pub fn set_effects_level(&self, level: &str);
}
// cache.rs — <cache>/lyrics/<video_id>.json
pub const PIPELINE_VERSION: u64 = 12;
pub struct Entry { pub preferred_source: Option<String>, pub results: Vec<(String, LyricsResult)> }
impl Entry { pub fn get(&self, source: &str) -> Option<&LyricsResult>; }
pub struct LyricsCache;
impl LyricsCache {
    pub fn new(paths: &Paths) -> Self; pub fn load(&self, video_id: &str) -> Option<Entry>;
    pub fn get_result(&self, video_id: &str, order: Option<&[String]>, accept_rank: u8) -> Option<LyricsResult>;
    pub fn get_alternatives(&self, video_id: &str) -> Vec<(String, LyricsResult)>;
    pub fn get_preferred(&self, video_id: &str) -> Option<String>;
    pub fn has_source(&self, video_id: &str, source: &str) -> bool;
    pub fn add_result(&self, video_id: &str, result: &LyricsResult, user_choice: bool);
    pub fn add_results(&self, video_id: &str, results: &[LyricsResult]);
    pub fn set_preferred(&self, video_id: &str, source: Option<&str>); pub fn clear_user_choice(&self, video_id: &str);
    pub fn invalidate(&self, video_id: &str); pub fn clear_all(&self) -> usize;
}
// own.rs — <data>/my_lyrics/<video_id>.lrc (survives cache clear)
pub const SOURCE: &str = tr_noop!("My Lyrics");
pub struct OwnLyrics;
impl OwnLyrics {
    pub fn new(paths: &Paths) -> Self; pub fn text(&self, video_id: &str) -> Option<String>;
    pub fn get(&self, video_id: &str) -> Option<LyricsResult>;
    pub fn save(&self, video_id: &str, text: &str) -> std::io::Result<()>; pub fn delete(&self, video_id: &str);
}
pub fn parse(text: &str) -> LyricsResult;         // TTML, LRC, or plain text
pub fn to_text(lines: &[LyricLine]) -> String;
// timing.rs — lyrics_offsets.json, key "<video_id>|<source>", seconds (positive = ahead)
pub struct Offsets;
impl Offsets {
    pub fn new(paths: &Paths) -> Self; pub fn get(&self, video_id: &str, source: &str) -> f64;
    pub fn set(&self, video_id: &str, source: &str, seconds: f64);
}
```
### 5.4 Parsing/timing/romanization helpers
```rust
// lrc.rs
pub enum Secondary { Romanization, Translation }
pub fn parse_lrc_text(lrc: &str) -> Vec<LyricLine>;
pub fn read_word_stamps(lines: &mut [LyricLine]);
pub fn to_lrc(lines: &[LyricLine]) -> String;
pub fn plain_lines(text: &str) -> Vec<LyricLine>;
pub fn attach_secondary_lrc(lines: &mut [LyricLine], lrc: &str, key: Secondary) -> usize;
pub fn strip_leading_credits(lines: Vec<LyricLine>) -> Vec<LyricLine>;
pub fn strip_leading_watermarks(mut lines: Vec<LyricLine>) -> Vec<LyricLine>;
// ttml.rs
pub fn time_to_seconds(value: &str) -> Option<f64>;
pub fn ttml_to_lines(ttml: &str) -> Vec<LyricLine>;
// romanize.rs
pub fn romanize_korean(text: &str) -> Option<String>;
pub fn romanize_cyrillic(text: &str) -> Option<String>;
pub fn romanize_locally(text: &str) -> Option<String>;
pub fn romanize_with_dictionary(text: &str) -> Option<String>;
pub fn fill_romanization_gaps(result: &mut LyricsResult);
pub fn norm_lyric_text(text: &str) -> String;
pub fn merge_romanization_by_text(lines: &mut [LyricLine], source: &[LyricLine]) -> usize;
// script.rs
pub fn is_cjk_char(ch: char) -> bool;
pub fn needs_reading(ch: char) -> bool;
pub fn is_non_latin_char(ch: char) -> bool;
pub fn is_kana(ch: char) -> bool;
pub fn is_han(ch: char) -> bool;
pub fn space_between(left: &str, right: &str) -> bool;
// matching.rs
pub trait Candidate { fn name(&self) -> &str; fn artist(&self) -> &str; fn duration(&self) -> u32; }
pub fn norm_for_match(text: &str) -> String;
pub fn repeats_line(second: &str, line: &str) -> bool;
pub fn titles_match(expected: &str, found: &str) -> bool;
pub fn artist_matches(expected: &str, found: &str) -> bool;
pub fn version_mismatch(query_title: &str, candidate_name: &str) -> bool;
pub fn duration_ok(expected: u32, found: u32) -> bool;
pub fn split_artists(artist: &str) -> Vec<String>;
pub fn is_generic_title(title: &str) -> bool;
pub fn title_variants(title: &str) -> Vec<String>;
pub fn candidate_matches(title: &str, artists: &[String], duration: u32, candidate: &impl Candidate) -> bool;
pub fn prefer_artist_matches<C: Candidate>(items: Vec<C>, artists: &[String]) -> Vec<C>;
pub fn gate<C: Candidate>(items: Vec<C>, title: &str, artist: &str, duration: u32) -> Vec<C>;
pub fn rank_matches<C: Candidate>(items: Vec<C>, title: &str, artist: &str, duration: u32) -> Vec<C>;
pub fn match_detail(artist: &str, duration: u32) -> String;
```
Timing helpers the current lyrics view owns (pure, candidates for `lyrics` core): `sweep_end_ms`, `leader_of`, `sung_with` in `src/ui/widgets/lyrics_view.rs`; `is_non_latin`, `second_line_for`, `synthesize_parts`, `normalize_parts`, `find_interludes`, `Effects`, `Part` in `src/ui/widgets/lyric_rows.rs`.
---
## 6. Downloads: `src/downloads/`
```rust
// mod.rs
pub enum Event {
    Queued { video_id: String, title: String },
    Named { video_id: String, title: String },
    Progress { video_id: String, fraction: f64 },
    Item { video_id: String, ok: bool, message: String },
    Advanced { done: usize, total: usize, title: String },
    Removed { video_id: String },
    Idle { downloaded: usize },
}
pub struct Downloads;
impl Downloads {
    pub fn new(paths: Paths, net: NetHandle, lyrics: Lyrics) -> (Arc<Self>, async_channel::Receiver<Event>);
    pub fn store(&self) -> &Store; pub fn is_downloaded(&self, video_id: &str) -> bool;
    pub fn local_path(&self, video_id: &str) -> Option<PathBuf>; pub fn downloaded_count(&self) -> usize;
    pub fn all(&self) -> Vec<Entry>; pub fn cached_cover(&self, video_id: &str) -> Option<PathBuf>;
    pub fn extract_cover(&self, video_id: &str) -> Option<PathBuf>; pub fn is_queued(&self, video_id: &str) -> bool;
    pub fn progress(&self) -> Option<(usize, usize)>;
    pub fn queue_tracks(self: &Arc<Self>, tracks: Vec<Track>, _album_title: &str, album_id: &str);
    pub fn register_playlist(&self, playlist_id: &str, title: &str, tracks: Vec<Track>);
    pub fn cancel(&self, video_id: &str) -> bool; pub fn delete(&self, video_id: &str) -> bool;
    pub fn is_busy(&self) -> bool; pub fn move_folder(&self, to: &Path) -> std::io::Result<usize>;
    pub fn migrate_layout(&self) -> (usize, usize);
}
pub fn relayout(paths: &Paths, store: &Store) -> (usize, usize);
pub fn move_tree(from: &Path, to: &Path) -> std::io::Result<usize>;
```
`Downloads` runs jobs on tokio (3 workers, yt-dlp). UI drains the `Receiver<Event>` (via `ctx.pump_downloads` today, replace with GPUI task) and calls store queries synchronously on the UI thread (in-memory). `move_folder` / `migrate_layout` block; call inside `net.spawn(async { tokio::task::spawn_blocking(...).await })`.
```rust
// store.rs — SQLite at <music_dir>/.mixtapes/library.db
pub struct Entry {
    pub video_id: String, pub title: String, pub artist: String, pub artist_id: String,
    pub album: String, pub album_id: String, pub track_number: Option<u32>,
    pub duration_seconds: Option<u32>, pub file_path: PathBuf, pub thumbnail_url: String,
    pub downloaded_at: String, pub file_size: i64, pub format: String, pub like_status: LikeStatus,
}
impl Entry { pub fn track(&self) -> Track; }
pub fn migrate_legacy_folder(music_dir: &Path);
pub fn rewrite_paths(music_dir: &Path, old_root: &Path);
pub struct Store;
impl Store {
    pub fn open(music_dir: &Path) -> Self; pub fn is_downloaded(&self, video_id: &str) -> bool;
    pub fn local_path(&self, video_id: &str) -> Option<PathBuf>; pub fn count(&self) -> usize;
    pub fn owner_of(&self, file_path: &Path) -> Option<String>; pub fn entry(&self, video_id: &str) -> Option<Entry>;
    pub fn all(&self) -> Vec<Entry>; pub fn add(&self, entry: &Entry); pub fn history_cache(&self) -> Option<String>;
    pub fn set_history_cache(&self, json: &str); pub fn forget(&self, video_id: &str);
    pub fn moved(&self, video_id: &str, new_path: &Path);
}
```
```rust
// naming.rs — layout prefs: download_format, download_folder_structure, use_songs_subdir
pub const FORMATS: [(&str, &str); 5] = [("opus", "opus"), ("mp3", "mp3"), ("m4a", "aac"), ("flac", "flac"), ("ogg", "vorbis")];
pub const DEFAULT_FORMAT: &str = "opus";
pub const FOLDER_STRUCTURES: [&str; 3] = ["artist_album", "artist", "flat"];
pub const DEFAULT_FOLDER_STRUCTURE: &str = "artist_album";
pub fn preferred_format(paths: &Paths) -> String;
pub fn codec_for(format: &str) -> &'static str;
pub fn folder_structure(paths: &Paths) -> String;
pub fn use_songs_subdir(paths: &Paths) -> bool;
pub fn truncate_bytes(name: &str, max_bytes: usize) -> String;
pub fn name_max(dir: &Path) -> usize;
pub fn safe_component(name: &str, max_bytes: usize) -> String;
pub fn download_dir(paths: &Paths, artist: &str, album: &str) -> PathBuf;
pub fn file_name(dir: &Path, title: &str, extension: &str) -> String;
pub fn disambiguated_name(dir: &Path, title: &str, extension: &str, video_id: &str) -> String;
pub fn playlists_dir(paths: &Paths) -> PathBuf;
// m3u.rs
pub fn write(paths: &Paths, store: &Store, playlist_id: &str, title: &str, tracks: &[Track]);
pub fn prune(paths: &Paths);
pub fn repoint(paths: &Paths, moves: &[(PathBuf, PathBuf)]);
// tags.rs
pub struct Tags {
    pub title: String, pub artist: String, pub album: String, pub album_artist: String,
    pub track_number: Option<u32>, pub track_total: Option<u32>, pub year: String, pub video_id: String, pub album_id: String,
}
pub fn write(path: &Path, tags: &Tags, cover: Option<&[u8]>);
pub fn embedded_cover(path: &Path) -> Option<Vec<u8>>;
```
New downloads write `.m3u8` mirrors under `<music_dir>/Playlists/`; `rewrite_paths` + `m3u::repoint` after folder moves. Uploads are separate (`net::uploads` + UI upload queue), not `Downloads`.
---
## 7. LocalLibrary: `src/local_library.rs`
SQLite `<data_dir>/local.db`. Ids prefixed `LOCAL_`.
```rust
pub const PREFIX: &str = "LOCAL_";
pub const LIKED_ID: &str = "LOCAL_LIKED";
pub const LIKED_TITLE: &str = tr_noop!("Liked Songs");
pub const LIKED_ART: &str = "https://www.gstatic.com/youtube/media/ytm/images/pbg/liked-songs-delhi-576.png";
pub const HERE: &str = tr_noop!("On this device");
pub fn is_local(id: &str) -> bool;
pub struct LocalLibrary; // open once, wrap in Arc
impl LocalLibrary {
    pub fn open(paths: &Paths) -> Arc<Self>;
    pub fn items(&self) -> Vec<MediaItem>;              // likes first, then playlists newest-change first
    pub fn playlist_items(&self) -> Vec<MediaItem>; pub fn title_of(&self, id: &str) -> Option<String>;
    pub fn details(&self, id: &str) -> Option<PlaylistDetails>; // same shape as network playlist page
    pub fn is_liked(&self, video_id: &str) -> bool; pub fn liked(&self) -> Vec<Track>;
    pub fn create(&self, title: &str, description: &str) -> String;
    pub fn edit(&self, id: &str, title: Option<&str>, description: Option<&str>); pub fn delete(&self, id: &str);
    pub fn add_tracks(&self, id: &str, tracks: &[Track]) -> usize; // returns count added (dedup)
    pub fn reorder_tracks(&self, id: &str, video_ids: &[&str]); pub fn remove_tracks(&self, id: &str, video_ids: &[String]);
    pub fn set_liked(&self, track: &Track, liked: bool);
    pub fn saved_items(&self) -> Vec<MediaItem>;        // YouTube playlists/albums saved without account
    pub fn is_saved(&self, id: &str) -> bool; pub fn set_saved(&self, item: &MediaItem, saved: bool);
    pub fn refresh_saved(&self, item: &MediaItem) -> bool; pub fn liked_stubs(&self) -> Vec<VideoId>;
    pub fn fill_liked(&self, track: &Track); pub fn subscriptions(&self) -> Vec<MediaItem>;
    pub fn is_subscribed(&self, artist_id: &str) -> bool; pub fn set_subscribed(&self, artist: &MediaItem, subscribed: bool);
    pub fn refresh_subscription(&self, artist: &MediaItem); pub fn log_play(&self, track: &Track);
    pub fn recent_plays(&self, limit: usize) -> Vec<Track>;       // newest first, unique
    pub fn play_history(&self, limit: usize) -> Vec<(Track, i64)>; // (track, unix seconds)
    pub fn forget_plays(&self, video_id: &str); pub fn top_plays(&self, since_secs: u64, limit: usize) -> Vec<Track>;
    pub fn plays_since(&self, since_secs: u64) -> Vec<Track>;
    pub fn track_or_stub(&self, video_id: &VideoId, known: Option<Track>) -> Track;
}
```
All methods are synchronous SQLite calls on the caller thread; safe to call from UI for small reads/writes. Play log retention: 180 days / 5000 rows.
---
## 8. Scrobbler, Discord, presence, platform media controls
### 8.1 `src/scrobbler.rs` (Last.fm + ListenBrainz)
```rust
pub enum Service { LastFm, ListenBrainz }
pub const SERVICES: [Service; 2] = [Service::LastFm, Service::ListenBrainz];
impl Service { pub fn key(self) -> &'static str; pub fn label(self) -> &'static str; }
pub enum ScrobbleError { Transient(String), Permanent(String), Auth(String) }
pub struct Entry {
    pub artist: String, pub track: String, pub album: String, pub video_id: String,
    pub timestamp: i64, pub duration: u64, pub attempts: u32,
}
pub struct Scrobbler;
impl Scrobbler {
    pub fn start(paths: &Paths, rt: &tokio::runtime::Handle) -> Arc<Self>; pub fn lastfm_configured(&self) -> bool;
    pub fn is_connected(&self, service: Service) -> bool; pub fn username(&self, service: Service) -> String;
    pub fn pending_count(&self) -> usize; pub fn last_error(&self) -> String; pub fn enabled(&self) -> bool;
    pub fn set_enabled(&self, enabled: bool); pub fn set_now_playing_enabled(&self, enabled: bool);
    pub fn set_muted(&self, muted: bool); pub fn stop(&self);
    pub fn on_track_started(&self, video_id: &str, title: &str, artist: &str, album: &str, duration: f64);
    pub fn refine_current_track(&self, video_id: &str, title: &str, artist: &str, album: &str);
    pub fn on_state_changed(&self, playing: bool); pub fn on_progress(&self, duration: f64, is_playing: bool);
    pub fn send_feedback(&self, artist: &str, title: &str, score: i8); // 1 like, -1 dislike, 0 clear
    pub async fn lastfm_request_token(&self) -> Result<(String, String), ScrobbleError>;
    pub async fn lastfm_finish_auth(&self, token: &str) -> Result<String, ScrobbleError>;
    pub async fn listenbrainz_connect(&self, token: &str) -> Result<String, ScrobbleError>;
    pub fn disconnect(&self, service: Service);
}
```
Wire from player events (as `src/presence.rs` does): on play started `on_track_started`, on metadata refinement `refine_current_track`, on play/pause `on_state_changed(playing)`, on every position tick `on_progress(duration, is_playing)`, on rating `send_feedback`; persist enabled/now-playing prefs via `paths.update_prefs` (keys `scrobble_enabled`, `scrobble_now_playing`; `Paths` is read at `start`). Credentials: `<data>/scrobbler.json`; backlog: `<data>/scrobble_queue.json`. Async auth methods can be called directly (or spawned via runtime handle); they do network IO themselves.
### 8.2 `src/discord.rs` (Rich Presence, plain worker thread)
```rust
pub const STATUS_DISPLAY_KEYS: [&str; 3] = ["app_name", "artist", "song_title"];
pub const STATUS_DISPLAY_DEFAULT: &str = "artist";
pub struct Snapshot {
    pub status: PlaybackStatus, pub has_track: bool, pub title: String, pub artist: String,
    pub album: String, pub thumb: String, pub position: f64, pub duration: f64,
}
pub struct Options { pub status_display: String, pub small_icon: bool, pub hide_on_pause: bool }
impl Options { pub fn read(prefs: &serde_json::Map<String, Value>) -> Self; }
pub fn enabled_pref(prefs: &serde_json::Map<String, Value>) -> bool; // "discord_rpc_enabled" default true
pub fn build_activity(snap: &Snapshot, options: &Options, now_ms: i64) -> Option<Value>;
pub fn now_ms() -> i64;
pub struct Discord;
impl Discord {
    pub fn new(enabled: bool) -> Self;
    pub fn status(&self) -> String;     // "Connected"/"Disconnected"/"Disabled" (localized)
    pub fn is_enabled(&self) -> bool; pub fn set_enabled(&self, enabled: bool);
    pub fn update(&self, activity: Option<Value>); // None clears
    pub fn stop(&self);
}
```
UI call pattern: build `Snapshot` from player state and current `Options::read(&prefs)`, call `discord.update(build_activity(&snap, &options, now_ms()))` on status/title/artist/thumb/video-id/duration/seek changes. Prefs: `discord_rpc_enabled`, `discord_rpc_status_display`, `discord_rpc_small_icon_enabled`, `discord_rpc_hide_pause_enabled`.
### 8.3 `src/presence.rs` (GTK wiring; reimplement for GPUI)
```rust
pub fn wire(ctx: &Rc<App>);
pub fn update_discord(ctx: &App);
```
`wire` subscribes to `Player::on_play` (`PlayEvent::Started/Refined/Rated`) and `PlayerState` signals (`status`, `position`) to drive `Scrobbler`; `wire_discord` subscribes to `PlayerState` properties `status, title, artist, thumbnail-url, video-id, duration` plus `seeked`. GPUI equivalent: subscribe to your player state changes / playback events and call the same methods.
### 8.4 `src/mpris.rs` + `src/now_playing.rs` + `src/smtc.rs` (GTK-bound, per-platform)
Linux MPRIS (`org.mpris.MediaPlayer2.Mixtapes`):
```rust
pub struct Mpris;
impl Mpris {
    pub fn start(ctx: &Rc<App>) -> Rc<Self>; pub fn shutdown(&self);
}
```
It mirrors `PlayerState` into an `Arc<Mutex<Snapshot>>` (status, ids, metadata, duration/position, volume, shuffle, repeat, queue bounds), publishes on D-Bus via `mpris_server` on tokio (`net.spawn`), writes square JPEG art to `<cache>/mpris/mpris_art_<id>.jpg`, and sends D-Bus commands over channel to the UI thread: `Play, Pause, PlayPause, Next, Previous, Stop, SeekBy(i64 micros), SetPosition(f64 secs), SetVolume(f64), SetShuffle(bool), SetLoop(RepeatMode), Raise, Quit`. Bus published on first play and withdrawn when queue empty. `now_playing.rs` is the macOS `MPNowPlayingInfoCenter` implementation with the same `Mpris::start(&Rc<App>) -> Rc<Self>` / `shutdown(&self)` surface; `smtc.rs` is Windows SMTC. All three depend on GTK/glib signals today.
---
## 9. Audio: `src/audio/mod.rs`
One dedicated audio thread owns the GStreamer playbin and a glib main loop; commands go in over unbounded channel, events come out over `control` (unbounded, lossless) and `telemetry` (bounded 64, newest-wins).
```rust
pub enum AudioCommand {
    Load { uri: String, generation: u64, auth: Option<HttpAuth> },
    ArmNext { uri: String, generation: u64, auth: Option<HttpAuth> },
    DisarmNext,
    Play,
    Pause,
    Stop,
    Seek { seconds: f64 },
    Describe { reply: async_channel::Sender<String> },
    SetVolume(f64),
    SetMute(bool),
    SetGain(f64),
    Shutdown,
}
pub enum AudioEvent {
    StateChanged { generation: u64, status: PlaybackStatus },
    StreamStarted { generation: u64 },
    Prerolled { generation: u64 },
    EndOfStream { generation: u64 },
    Error { generation: u64, message: String, debug: Option<String> },
    VolumeChanged { volume: f64, muted: bool },  // cubic (user-facing) scale
}
pub enum AudioTelemetry {
    Position { generation: u64, position: f64, duration: Option<f64> },
    Spectrum { generation: u64, stream_time: i64, bands: Vec<f32> },
}
pub struct AudioEvents {
    pub control: async_channel::Receiver<AudioEvent>, pub telemetry: async_channel::Receiver<AudioTelemetry>,
}
pub struct AudioHandle;
impl AudioHandle {
    pub fn send(&self, cmd: AudioCommand);   // blocking send; logs if thread gone
    pub fn shutdown(&self);
}
pub fn spawn() -> anyhow::Result<(AudioHandle, AudioEvents)>; // call after gst::init()
pub fn is_live_uri(uri: &str) -> bool;
```
Every event carries the load `generation`; controller must drop events whose generation != current. Use `AudioHandle::send` from UI thread (non-blocking in practice, unbounded). `AudioEvents` receivers are handed to the player/controller once; a GPUI task can `recv().await` on them. `Describe { reply }` answer arrives on the reply channel. GStreamer calls use glib main loop currently; GPUI port only needs to keep the dedicated thread design (and `gst::init`).
---
## 10. Existing `src/ui` pure logic to reuse/move to core
These are UI-independent or mostly pure and should be moved into core modules (or duplicated) for GPUI:
- **`src/ui/pages/track_list.rs`** — pure `TrackList` state machine (only imports `std`, `model`, `net::cache`, `net::playlists`; lives under `ui` today). Move as-is:
  `SORT_DEFAULT: u32 = 0`, `SORT_TITLE = 1`, `SORT_ARTIST = 2`, `SORT_ALBUM = 3`, `SORT_DURATION = 4`, `SORT_VIEWS = 5`, `SORT_ADDED = 6`; `pub fn needs_metric(sort_type: u32) -> bool`; `TrackList` methods: `source(&self) -> &[Track]`, `fetched`, `rendered`, `visible(&self) -> Vec<Track>`, `is_empty`, `set(Vec<Track>)`, `extend`, `set_fetched`, `set_rendered`, `render_chunk(usize) -> Vec<Track>`, `fully_rendered`, `clear`, `remove(impl Fn(&Track)->bool) -> bool`, `filter() -> &str`, `set_filter(String)`, `filtering`, `matches() -> Vec<Track>`, `in_source_order`, `drag_keys(&str) -> Vec<String>`, `move_tracks(&[String], &str, bool) -> Option<(Vec<Track>, Option<Track>)>`, `sort_type`, `descending`, `set_order(u32, bool)`, `sorted(Vec<Track>) -> Vec<Track>`, `sorted_source() -> Vec<Track>`, `metric(u32) -> SortMetric`, `has_metric(u32)`, `set_metric(u32, SortMetric)`, `drop_metrics()`, `is_selected(&str)`, `selected_count`, `has_selection`, `select(&str, bool)`, `select_visible`, `clear_selection`, `selected_tracks() -> Vec<Track>`, `selected_ids() -> Vec<String>`; free `pub fn row_key(track: &Track) -> &str`.
- **`src/ui/color_utils.rs`** — pure OKLCh/contrast toolkit: `pub type Rgb = (f64, f64, f64)`, `WCAG_AA=4.5`, `WCAG_AAA=7.0`, `relative_luminance`, `contrast_ratio`, `rgb_to_oklch`, `oklch_to_rgb`, `best_foreground`, `ensure_contrast`, `clamp_lightness`, `gray`, `overlay_for_contrast`, `overlay_clear_of`, `mix`, `to_css`, `from_hex` (exact signatures in file). Move to core.
- **`src/ui/cover_effects.rs`** — pure image effects/caching (tokio + image, no GTK): `pub struct BlurredCover { pub path: PathBuf, pub backdrop: (f64, f64) }`, `pub async fn get_blurred_cover(http: reqwest::Client, cache_dir: PathBuf, url: String, dark: bool) -> Option<BlurredCover>`, `pub fn cover_detail(img: &RgbImage) -> f64`, `pub fn pick_accent(img: &RgbImage) -> Option<Rgb>`, `pub async fn get_dominant_color(http: reqwest::Client, cache_dir: PathBuf, url: String) -> Option<Rgb>`. Called via `net.spawn`; move to core.
- **`src/ui/appearance.rs`** — GTK CSS layer, but color derivation math inside `set_dynamic_accent`/`derive_colors` is reusable for GPUI theme generation: `solid = clamp_lightness(rgb, 0.45, 0.85)`, ensure contrast vs `#242424`/`#fafafa` at 3.0, `view_bg = mix(view_bg_theme, solid, 0.08)`, `standalone = ensure_contrast(solid, view_bg, target)`, `accent_fg = best_foreground(solid, 3.5)`, `row_bg = mix(view_bg, solid, 0.18)`, `playing_fg = ensure_contrast(standalone, row_bg, target.max(7.0))`, sidebar overlay via `rgb_to_oklch`/`overlay_for_contrast` with chroma*0.15, alpha 0.16, separation 1.17, visualizer bar via `overlay_clear_of(bar_base, standalone, 0.6, label_fg, target)`. Constants at top of file (`SIDEBAR_*, ACCENT_FG_MIN_CONTRAST`, etc.).
- **Time/duration formatting** — `src/ui/mod.rs`: `pub fn format_time(seconds: f64) -> String` (`"m:ss"` / `"h:mm:ss"`), `pub fn high_res_url(url: &str, target_size: Option<u32>) -> String` (cover URL upscaler), plus `model::MediaItem::duration_text`. `src/ui/pages/playlist.rs`: private `fn long_duration(total: u32) -> String` ("1 hr 5 min"/"4 min 12 sec"), `fn short_duration(total: u32) -> String` ("1 hr 5 min"/"4 min"), `fn count_text(n: usize, podcast: bool) -> String`, `fn truncate_description(text: &str) -> String`, `fn privacy_label(text: String) -> String`, `fn capitalize(text: String) -> String`, `fn artist_markup(artists: &[Person]) -> String`, `fn yt_music_link(item_id: &str, is_album: bool, audio_playlist_id: Option<&str>) -> String`, `fn shown_list_title(playlist_id: &str, cached: &str) -> String`, `fn shown_list_description(playlist_id: &str, cached: &str) -> String`.
- **Sort/search/shelf logic** — `src/ui/pages/library.rs`: `const SORT_RECENT/OLDEST/NAME/NAME_REVERSED`, `const SORT_LABELS`, `struct SortRow { pinned, title, position }`, `fn compare_rows(sort: u32, a: &SortRow, b: &SortRow) -> Ordering`, `fn matches_query(item: &MediaItem, query: &str) -> bool` (title contains, plus artist for albums), library cache JSON read/write (`library_cache.json`) is GTK-coupled I/O; `src/ui/pages/history.rs`: `fn heading_for(days_ago: i64, month: &str) -> String`, `fn local_heading(played_at: i64, now: &glib::DateTime) -> Option<String>` (replace glib date with core date), `fn matches_query(track: &Track, query: &str) -> bool`, `fn subtitle(track: &Track) -> String`, `fn as_item(track: &Track) -> MediaItem`; `src/ui/pages/explore.rs`: `fn search_queue_title(query: &str) -> String`, `fn capped(items: &[MediaItem], limit: usize) -> &[MediaItem]`; `src/ui/pages/artist.rs`: `shelf_source`, `build_queue_tracks` rules; already-core equivalents in `net::home` (`arrange`, `classify_section`, `section_icon`), `net::local_feed` (`merge`, `quick_pick_seeds`, `build`), `net::playlists::track_search_text`.
- **Recents** — `src/ui/recent_searches.rs`: private `fn remembered(mut list: Vec<String>, query: &str) -> Vec<String>` (dedup prefix repl, cap 7; pref `recent_searches`), plus `RecentSearches::remember/hide/show` (GTK). `src/ui/widgets/add_to_playlist.rs`: `pub fn mark_playlist_used(paths: &Paths, playlist_id: &str)` and recents load/sort (newest-used first, then API order; file `<cache>/playlist_recents.json`, cap 200).
- **Lyrics pure rules** — `src/ui/widgets/lyric_rows.rs`: `pub enum Effects { Off, Subtle, Full }` + `from_pref(&str)`, `pub struct Part { start_ms, end_ms, text, space_after, byte_start, byte_end }`, `pub fn is_non_latin(&str) -> bool`, `pub fn second_line_for<'a>(line: &'a LyricLine, mode: &str) -> (Option<&'a str>, Option<&'a [LyricPart]>)`, `pub fn synthesize_parts(text: &str, start_ms: i64, end_ms: Option<i64>) -> Vec<Part>`, `pub fn normalize_parts(raw: &[LyricPart]) -> Vec<Part>`, `pub fn find_interludes(lines: &[LyricLine]) -> Vec<(f64, f64)>`; `src/ui/widgets/lyrics_view.rs` private timing helpers `fn sweep_end_ms(lines: &[LyricLine], idx: usize, synced: bool) -> Option<i64>`, `fn leader_of(lines: &[LyricLine], idx: usize) -> usize`, `fn sung_with(lines: &[LyricLine], idx: usize) -> std::ops::Range<usize>`.
- **Subtitles/menus** — `src/ui/widgets/song_list.rs`: `pub fn search_subtitle(item: &MediaItem) -> String` pure (kind word + artists/album/count/views); `src/ui/playlist_ops.rs`: `add_tracks` and `ask_new_playlist` contain the workflow rules (local vs network routing, duplicate check `tracks_already_in` → dialog Skip/Add Anyway, `create_playlist` + `await_playlist`, mark recents, toasts) — GTK dialogs must be rebuilt in GPUI, but keep the ordering/rules; `src/ui/widgets/add_to_playlist.rs` fill/sort logic is reusable. `src/ui/cover.rs` has pure-ish helpers `is_downloaded`, `cached_track_art`, `init_disk_cache`, `disk_copy`, plus GTK `CoverImage`; `init_disk_cache(&cache_dir)` just sets `<cache>/covers` disk cache.
- **Navigation types** — `src/ui/context.rs`: `NavRequest` enum (`Playlist, Album, Artist, Category, AllMoods, Search, Discography`) and `Navigator` (`set_sink`, `set_library_refresh`, `set_library_card_refresh`, `set_upload_picker`, `pick_uploads`, `refresh_library_card`, `refresh_library`, `go`); `UiContext` currently holds `player, net, paths, nav, online, downloads, lyrics, local, compact` and download/compact listeners — a GPUI app root should keep the same service handles and event pumps.
