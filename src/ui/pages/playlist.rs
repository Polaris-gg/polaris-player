//! GPUI playlist, album and virtual list page.
//!
//! Serves user playlists, Liked Music, albums, podcasts, radio lists, local
//! playlists and the virtual Downloads / Uploads / uploaded-artist pages. The
//! page renders a header with cover, description, metadata and actions, a sort
//! and selection toolbar, and a chunked track list with multi-select and a row
//! context menu.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::StyledExt as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    div, px, AnyElement, App, ClickEvent, ClipboardItem, Context, Div, Entity, FontWeight,
    IntoElement, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Subscription,
    WeakEntity, Window,
};

use crate::core::CoreRef;
use crate::local_library;
use crate::model::{HttpAuth, LikeStatus, MediaItem, Named, Person, Track, VideoId};
use crate::net::cache::{CachedMeta, CachedPlaylist, SortMetric};
use crate::net::playlists::{self, PlaylistDetails};
use crate::net::uploads;
use crate::net::ytmusic::NetError;
use crate::queue::QueueSource;
use crate::state::PlayerEvent;
use crate::ui::account_dialogs;
use crate::ui::components::{
    explicit_badge, icon, icon_button, like_color, like_icon, pill_button, secondary_pill,
    spinner, ROW_RADIUS,
};
use crate::ui::cover::cover_art;
use crate::ui::playlist_dialogs;
use crate::ui::root::AppRoot;
use crate::ui::theme::{theme_for, AppTheme};
use crate::ui::format_track_time;

const INITIAL_RENDER_LIMIT: usize = 100;
const RENDER_CHUNK: usize = 100;
const AUTO_REFRESH_DELAY: Duration = Duration::from_secs(2);

#[derive(Clone, Debug)]
pub enum VirtualSource {
    Downloads,
    Uploads,
    UploadArtist { browse_id: String, name: String },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum SortKind {
    Default,
    Title,
    Artist,
    Album,
    Duration,
    Views,
    Added,
}

impl SortKind {
    const ALL: [SortKind; 7] = [
        SortKind::Default,
        SortKind::Title,
        SortKind::Artist,
        SortKind::Album,
        SortKind::Duration,
        SortKind::Views,
        SortKind::Added,
    ];

    fn label(self) -> &'static str {
        match self {
            SortKind::Default => "Default",
            SortKind::Title => "Title",
            SortKind::Artist => "Artist",
            SortKind::Album => "Album",
            SortKind::Duration => "Duration",
            SortKind::Views => "Most viewed",
            SortKind::Added => "Recently added",
        }
    }

    fn needs_metric(self) -> bool {
        matches!(self, SortKind::Views | SortKind::Added)
    }

    fn metric_kind(self) -> &'static str {
        match self {
            SortKind::Views => "views",
            SortKind::Added => "added",
            _ => "",
        }
    }
}

/// Local filter, sort and selection state for the rendered rows.
struct TrackListModel {
    fetched: Vec<Track>,
    filter: String,
    sort: SortKind,
    descending: bool,
    selected: HashSet<String>,
    metrics: HashMap<SortKind, SortMetric>,
}

impl Default for TrackListModel {
    fn default() -> Self {
        Self {
            fetched: Vec::new(),
            filter: String::new(),
            sort: SortKind::Default,
            descending: false,
            selected: HashSet::new(),
            metrics: HashMap::new(),
        }
    }
}

impl TrackListModel {
    fn set_tracks(&mut self, tracks: Vec<Track>) {
        self.fetched = tracks;
        self.sort = SortKind::Default;
        self.descending = false;
        self.selected.clear();
        self.metrics.clear();
    }

    fn clear_metrics(&mut self) {
        self.metrics.clear();
    }

    fn set_filter(&mut self, text: &str) {
        self.filter = text.trim().to_lowercase();
    }

    fn displayed(&self) -> Vec<Track> {
        let filter = self.filter.as_str();
        let mut rows: Vec<Track> = if filter.is_empty() {
            self.fetched.clone()
        } else {
            self.fetched
                .iter()
                .filter(|track| {
                    let (title, artist, album) = playlists::track_search_text(track);
                    title.contains(filter) || artist.contains(filter) || album.contains(filter)
                })
                .cloned()
                .collect()
        };
        self.sort_tracks(&mut rows);
        rows
    }

    fn sort_tracks(&self, tracks: &mut Vec<Track>) {
        match self.sort {
            SortKind::Default => {
                if self.descending {
                    tracks.reverse();
                }
            }
            SortKind::Title => {
                tracks.sort_by_cached_key(|track| track.title.to_lowercase());
                if self.descending {
                    tracks.reverse();
                }
            }
            SortKind::Artist => {
                tracks.sort_by_cached_key(|track| {
                    let artist = track
                        .artists
                        .first()
                        .map(|a| a.name.to_lowercase())
                        .unwrap_or_else(|| track.artist.to_lowercase());
                    (artist, track.title.to_lowercase())
                });
                if self.descending {
                    tracks.reverse();
                }
            }
            SortKind::Album => {
                tracks.sort_by_cached_key(|track| {
                    let album = track
                        .album
                        .as_ref()
                        .map(|a| a.name.to_lowercase())
                        .unwrap_or_default();
                    (album, track.title.to_lowercase())
                });
                if self.descending {
                    tracks.reverse();
                }
            }
            SortKind::Duration => {
                tracks.sort_by_key(|track| track.duration_seconds.unwrap_or(0));
                if self.descending {
                    tracks.reverse();
                }
            }
            SortKind::Views | SortKind::Added => {
                let Some(metric) = self.metrics.get(&self.sort) else {
                    return;
                };
                let (mut ranked, unranked): (Vec<Track>, Vec<Track>) = std::mem::take(tracks)
                    .into_iter()
                    .partition(|track| metric.contains_key(track.video_id.as_str()));
                ranked.sort_by_key(|track| metric.get(track.video_id.as_str()).copied().unwrap_or(0));
                if !self.descending {
                    ranked.reverse();
                }
                ranked.extend(unranked);
                *tracks = ranked;
            }
        }
    }

    fn has_metric(&self, kind: SortKind) -> bool {
        self.metrics.contains_key(&kind)
    }

    fn set_metric(&mut self, kind: SortKind, metric: SortMetric) {
        self.metrics.insert(kind, metric);
    }

    fn selected_tracks(&self) -> Vec<Track> {
        let mut picked: Vec<Track> = self
            .fetched
            .iter()
            .filter(|track| self.selected.contains(track.video_id.as_str()))
            .cloned()
            .collect();
        self.sort_tracks(&mut picked);
        picked
    }

    fn selected_count(&self) -> usize {
        self.selected.len()
    }

    fn has_selection(&self) -> bool {
        !self.selected.is_empty()
    }

    fn is_selected(&self, video_id: &str) -> bool {
        !video_id.is_empty() && self.selected.contains(video_id)
    }

    fn select(&mut self, video_id: &str, on: bool) {
        if video_id.is_empty() {
            return;
        }
        if on {
            self.selected.insert(video_id.to_owned());
        } else {
            self.selected.remove(video_id);
        }
    }

    fn clear_selection(&mut self) {
        self.selected.clear();
    }

    fn select_visible(&mut self, visible: &[Track]) {
        for track in visible {
            self.select(&track.video_id.0, true);
        }
    }

    fn remove(&mut self, mut drop: impl FnMut(&Track) -> bool) -> bool {
        let before = self.fetched.len();
        self.fetched.retain(|track| !drop(track));
        let removed = self.fetched.len() != before;
        if removed {
            let fetched_ids: HashSet<String> = self
                .fetched
                .iter()
                .map(|t| t.video_id.0.clone())
                .collect();
            self.selected.retain(|id| fetched_ids.contains(id));
        }
        removed
    }

    fn update_like(&mut self, video_id: &str, status: LikeStatus) {
        for track in &mut self.fetched {
            if track.video_id.0 == video_id {
                track.like_status = status;
            }
        }
    }
}

enum Fetched {
    Details(Box<PlaylistDetails>),
    Raw { title: Option<String>, tracks: Vec<Track> },
}

pub struct PlaylistPage {
    core: CoreRef,
    root: Entity<AppRoot>,
    id: String,
    title: String,
    description: String,
    description_expanded: bool,
    thumb: Option<String>,
    author: Vec<Person>,
    author_text: String,
    kind_label: String,
    privacy: Option<String>,
    year: Option<String>,
    stats: String,
    empty_message: String,
    is_album: bool,
    is_podcast: bool,
    is_local: bool,
    is_uploads: bool,
    is_owned: bool,
    is_editable: bool,
    is_saved: bool,
    header_says_saved: bool,
    library_choice: Option<bool>,
    library_item: Option<MediaItem>,
    audio_playlist_id: Option<String>,
    virtual_source: Option<VirtualSource>,
    model: TrackListModel,
    render_limit: usize,
    multi_select: bool,
    loading: bool,
    metric_loading: bool,
    generation: u64,
    _subscriptions: Vec<Subscription>,
}

impl PlaylistPage {
    fn base(core: CoreRef, root: Entity<AppRoot>, cx: &mut Context<Self>) -> Self {
        let sub = cx.subscribe(&core.hub, |_this, _hub, _event: &PlayerEvent, cx| {
            cx.notify();
        });
        Self {
            core,
            root,
            id: String::new(),
            title: String::new(),
            description: String::new(),
            description_expanded: false,
            thumb: None,
            author: Vec::new(),
            author_text: String::new(),
            kind_label: "Playlist".to_owned(),
            privacy: None,
            year: None,
            stats: String::new(),
            empty_message: "This playlist has no songs".to_owned(),
            is_album: false,
            is_podcast: false,
            is_local: false,
            is_uploads: false,
            is_owned: false,
            is_editable: false,
            is_saved: false,
            header_says_saved: false,
            library_choice: None,
            library_item: None,
            audio_playlist_id: None,
            virtual_source: None,
            model: TrackListModel::default(),
            render_limit: INITIAL_RENDER_LIMIT,
            multi_select: false,
            loading: true,
            metric_loading: false,
            generation: 0,
            _subscriptions: vec![sub],
        }
    }

    pub fn new_playlist(
        core: CoreRef,
        root: Entity<AppRoot>,
        id: String,
        title: String,
        thumb: Option<String>,
        album: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = Self::base(core, root, cx);
        page.id = id.clone();
        page.title = title;
        page.thumb = thumb;
        page.is_local = local_library::is_local(&id);
        page.is_album = album || is_album_id(&id) || id.starts_with("FEmusic_library_privately_owned");
        page.is_uploads = id.starts_with("FEmusic_library_privately_owned") || id.starts_with("UPLOAD");
        page.kind_label = if page.is_album { "Album".to_owned() } else { "Playlist".to_owned() };
        if id == "DOWNLOADS" {
            page.virtual_source = Some(VirtualSource::Downloads);
            if page.title.is_empty() {
                page.title = tr!("Downloaded Songs");
            }
        } else if id == "UPLOADS" {
            page.virtual_source = Some(VirtualSource::Uploads);
            if page.title.is_empty() {
                page.title = tr!("Uploaded Songs");
            }
        }
        page.load(cx, false);
        page
    }

    pub fn new_virtual(
        core: CoreRef,
        root: Entity<AppRoot>,
        source: VirtualSource,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = Self::base(core, root, cx);
        match &source {
            VirtualSource::Downloads => {
                page.id = "DOWNLOADS".to_owned();
                page.title = tr!("Downloaded Songs");
                page.empty_message = "Nothing here is downloaded".to_owned();
            }
            VirtualSource::Uploads => {
                page.id = "UPLOADS".to_owned();
                page.title = tr!("Uploaded Songs");
                page.is_uploads = true;
                page.empty_message = "No uploaded songs".to_owned();
            }
            VirtualSource::UploadArtist { browse_id, name } => {
                page.id = format!("UPLOAD_ARTIST::{browse_id}");
                page.title = if name.is_empty() { tr!("Uploaded Songs") } else { name.clone() };
                page.is_uploads = true;
                page.empty_message = "No uploaded songs".to_owned();
            }
        }
        page.virtual_source = Some(source);
        page.load(cx, false);
        page
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn playlist_id(&self) -> &str {
        &self.id
    }

    pub fn description(&self) -> &str {
        &self.description
    }

    pub fn privacy(&self) -> Option<&str> {
        self.privacy.as_deref()
    }

    pub fn set_filter(&mut self, text: &str, cx: &mut Context<Self>) {
        self.model.set_filter(text);
        self.render_limit = INITIAL_RENDER_LIMIT;
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.description_expanded = false;
        self.load(cx, true);
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.description_expanded = false;
        self.load(cx, true);
    }

    pub fn reload_downloads(&mut self, cx: &mut Context<Self>) {
        if !self.is_downloads_page() {
            cx.notify();
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        self.reload_downloads_inner();
        cx.notify();
    }

    // -- loading ----------------------------------------------------------

    fn is_offline(&self) -> bool {
        crate::net::offline::sealed() || !self.core.online.is_online()
    }

    fn is_virtual(&self) -> bool {
        self.virtual_source.is_some()
            || matches!(self.id.as_str(), "DOWNLOADS" | "UPLOADS" | "HISTORY")
            || self.id.starts_with("UPLOAD_ARTIST::")
    }

    fn is_downloads_page(&self) -> bool {
        self.id == "DOWNLOADS"
            || self
                .virtual_source
                .as_ref()
                .is_some_and(|source| matches!(source, VirtualSource::Downloads))
    }

    fn is_uploads_page(&self) -> bool {
        self.is_uploads
            || self.virtual_source.as_ref().is_some_and(|source| {
                matches!(source, VirtualSource::Uploads | VirtualSource::UploadArtist { .. })
            })
    }

    fn queue_id(&self) -> String {
        self.id.clone()
    }

    fn is_infinite(&self) -> bool {
        let id = self.queue_id();
        id.starts_with("RD") || id.starts_with("VLRD")
    }

    fn account_name(&self) -> Option<String> {
        match self.core.net.client().auth_state() {
            crate::net::ytmusic::AuthState::Authenticated(info) => Some(info.name),
            _ => None,
        }
    }

    fn reload_downloads_inner(&mut self) {
        let tracks: Vec<Track> = self
            .core
            .downloads
            .all()
            .into_iter()
            .map(|entry| entry.track())
            .collect();
        let total: u32 = tracks.iter().filter_map(|t| t.duration_seconds).sum();
        let n = tracks.len();
        if self.title.is_empty() {
            self.title = tr!("Downloaded Songs");
        }
        self.description.clear();
        self.description_expanded = false;
        self.author.clear();
        self.author_text.clear();
        self.privacy = None;
        self.year = None;
        self.kind_label.clear();
        self.is_album = false;
        self.is_podcast = false;
        self.is_local = false;
        self.is_uploads = false;
        self.is_owned = false;
        self.is_editable = false;
        self.is_saved = false;
        self.stats = download_stats(n, total);
        self.empty_message = "Nothing here is downloaded".to_owned();
        self.model.set_tracks(tracks);
        self.loading = false;
    }

    fn load(&mut self, cx: &mut Context<Self>, clear_cache: bool) {
        self.generation = self.generation.wrapping_add(1);
        let generation_id = self.generation;
        self.metric_loading = false;
        self.loading = true;
        let source = self.virtual_source.clone();
        if let Some(source) = source {
            match source {
                VirtualSource::Downloads => {
                    self.reload_downloads_inner();
                    cx.notify();
                    return;
                }
                VirtualSource::Uploads => {
                    self.description.clear();
                    self.author.clear();
                    self.author_text.clear();
                    self.privacy = None;
                    self.year = None;
                    self.description_expanded = false;
                    self.is_album = false;
                    self.is_podcast = false;
                    self.is_owned = false;
                    self.is_editable = false;
                    self.is_saved = false;
                    self.model.clear_selection();
                    self.loading = true;
                    if clear_cache {
                        self.model.set_tracks(Vec::new());
                    }
                    if self.is_offline() {
                        self.loading = false;
                        self.stats.clear();
                        self.empty_message = "You're offline".to_owned();
                        cx.notify();
                        return;
                    }
                    self.empty_message = "No uploaded songs".to_owned();
                    let api = self.core.net.client().api();
                    let handle = self
                        .core
                        .net
                        .spawn(async move { playlists::get_upload_songs(&*api).await });
                    cx.spawn(async move |this, cx| {
                        let result = handle.await;
                        let _ = this.update(cx, |this, cx| {
                            if this.generation != generation_id {
                                return;
                            }
                            this.loading = false;
                            match result {
                                Ok(Ok(tracks)) => {
                                    let total: u32 =
                                        tracks.iter().filter_map(|t| t.duration_seconds).sum();
                                    this.kind_label = "Uploads".to_owned();
                                    this.stats = upload_stats(tracks.len(), total);
                                    this.model.set_tracks(tracks);
                                    this.empty_message = "No uploaded songs".to_owned();
                                }
                                Ok(Err(err)) => {
                                    tracing::warn!(%err, "upload songs fetch failed");
                                    this.empty_message = "Couldn't load uploaded songs".to_owned();
                                }
                                Err(_) => {}
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                    cx.notify();
                    return;
                }
                VirtualSource::UploadArtist { browse_id, name } => {
                    self.description.clear();
                    self.author.clear();
                    self.author_text.clear();
                    self.privacy = None;
                    self.year = None;
                    self.description_expanded = false;
                    self.is_album = false;
                    self.is_podcast = false;
                    self.is_owned = false;
                    self.is_editable = false;
                    self.is_saved = false;
                    self.model.clear_selection();
                    if self.title.is_empty() && !name.is_empty() {
                        self.title = name.clone();
                    }
                    self.loading = true;
                    if clear_cache {
                        self.model.set_tracks(Vec::new());
                    }
                    if self.is_offline() {
                        self.loading = false;
                        self.stats.clear();
                        self.empty_message = "You're offline".to_owned();
                        cx.notify();
                        return;
                    }
                    self.empty_message = "No uploaded songs".to_owned();
                    let api = self.core.net.client().api();
                    let bid = browse_id.clone();
                    let handle = self.core.net.spawn(async move {
                        uploads::artist_songs(&*api, &bid, 200).await
                    });
                    cx.spawn(async move |this, cx| {
                        let result = handle.await;
                        let _ = this.update(cx, |this, cx| {
                            if this.generation != generation_id {
                                return;
                            }
                            this.loading = false;
                            match result {
                                Ok(Ok(tracks)) => {
                                    let total: u32 =
                                        tracks.iter().filter_map(|t| t.duration_seconds).sum();
                                    this.kind_label = "Uploads".to_owned();
                                    this.stats = upload_stats(tracks.len(), total);
                                    this.model.set_tracks(tracks);
                                    this.empty_message = "No uploaded songs".to_owned();
                                }
                                Ok(Err(err)) => {
                                    tracing::warn!(%err, "upload artist songs fetch failed");
                                    this.empty_message = "Couldn't load uploaded songs".to_owned();
                                }
                                Err(_) => {}
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                    cx.notify();
                    return;
                }
            }
        }

        if self.is_local {
            self.description_expanded = false;
            match self.core.local.details(&self.id) {
                Some(details) => {
                    let id_for_apply = self.id.clone();
                    self.apply_details(&id_for_apply, details, cx);
                    self.loading = false;
                    self.empty_message = "This playlist has no songs".to_owned();
                }
                None => {
                    self.loading = false;
                    self.title = "Playlist Not Found".to_owned();
                    self.kind_label = "Playlist".to_owned();
                    self.stats = count_text(0, false);
                    self.empty_message = "Playlist Not Found".to_owned();
                    self.model.set_tracks(Vec::new());
                }
            }
            cx.notify();
            return;
        }

        if clear_cache && !self.is_offline() {
            self.core.net.caches().drop_cached_tracks(&self.id);
            self.core.net.caches().disk().invalidate(&self.id);
            self.model.clear_metrics();
            self.model.set_tracks(Vec::new());
            self.render_limit = INITIAL_RENDER_LIMIT;
        }

        if self.is_offline() {
            let cached = self.core.net.caches().disk().get(&self.id);
            let mem = self.core.net.caches().cached_tracks(&self.id);
            let mut had = false;
            if let Some(cached) = cached {
                self.apply_cached_header(&cached);
                let mut rows = cached.tracks;
                if rows.is_empty() {
                    if let Some(memory) = mem {
                        rows = memory;
                    }
                }
                playlists::apply_known_audio_versions(&mut rows);
                let total: u32 = rows.iter().filter_map(|t| t.duration_seconds).sum();
                let n = rows.len();
                if !rows.is_empty() || !cached.title.is_empty() {
                    self.model.set_tracks(rows);
                    self.stats = stats_line(n, total, self.is_podcast);
                    had = true;
                }
            } else if let Some(mut memory) = mem {
                playlists::apply_known_audio_versions(&mut memory);
                let total: u32 = memory.iter().filter_map(|t| t.duration_seconds).sum();
                let n = memory.len();
                self.stats = stats_line(n, total, self.is_podcast);
                self.model.set_tracks(memory);
                had = true;
            }
            if !had {
                self.kind_label = "Offline".to_owned();
                self.stats = count_text(0, false);
                self.model.set_tracks(Vec::new());
            }
            self.empty_message = if had {
                "This playlist hasn't been cached for offline use".to_owned()
            } else if self.title.is_empty() {
                "You're offline".to_owned()
            } else {
                "This playlist hasn't been cached for offline use".to_owned()
            };
            self.loading = false;
            cx.notify();
            return;
        }

        let mem = self.core.net.caches().cached_tracks(&self.id);
        let disk = self.core.net.caches().disk().get(&self.id);
        let mut had_cached = false;
        if let Some(cached) = disk.as_ref() {
            self.apply_cached_header(cached);
            had_cached = true;
        }
        let rows_opt = mem.or_else(|| disk.as_ref().map(|c| c.tracks.clone()).filter(|t| !t.is_empty()));
        if let Some(mut rows) = rows_opt {
            if !rows.is_empty() {
                playlists::apply_known_audio_versions(&mut rows);
                let total: u32 = rows.iter().filter_map(|t| t.duration_seconds).sum();
                let n = rows.len();
                let podcast = self.is_podcast;
                self.model.set_tracks(rows);
                self.stats = stats_line(n, total, podcast);
                had_cached = true;
            }
        }
        if !had_cached {
            self.model.set_tracks(Vec::new());
            self.empty_message = "This playlist has no songs".to_owned();
        }
        self.loading = true;
        cx.notify();
        self.spawn_details_fetch(cx, generation_id, had_cached);
        self.warm_library_ids(cx);
    }

    fn spawn_details_fetch(&self, cx: &mut Context<Self>, generation_id: u64, delayed: bool) {
        let core = self.core.clone();
        let id = self.id.clone();
        cx.spawn(async move |this, cx| {
            if delayed {
                cx.background_executor().timer(AUTO_REFRESH_DELAY).await;
            }
            let still = this
                .update(cx, |this, _| this.generation == generation_id && this.id == id)
                .unwrap_or(false);
            if !still {
                return;
            }
            let api = core.net.client().api();
            let http = core.net.client().http().clone();
            let auth = core.net.client().media_auth();
            let id_c = id.clone();
            let handle = core
                .net
                .spawn(async move { fetch_details(&*api, &http, auth, id_c).await });
            let result = handle.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != generation_id || this.id != id {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(Ok(Fetched::Details(details))) => {
                        this.apply_details(&id, *details, cx);
                    }
                    Ok(Ok(Fetched::Raw { title, tracks })) => {
                        this.apply_raw(&id, title, tracks);
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(%err, id = %id, "playlist fetch failed");
                        if this.model.fetched.is_empty() {
                            this.empty_message = format!("Couldn't load this playlist: {err}");
                            this.stats = count_text(0, this.is_podcast);
                        }
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn warm_library_ids(&self, cx: &mut Context<Self>) {
        if !self.core.net.client().is_authenticated() || self.core.net.caches().library_ids().is_some() {
            return;
        }
        let api = self.core.net.client().api();
        let handle = self.core.net.spawn(playlists::fetch_library_ids(api));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok((ids, playlists))) = handle.await {
                let _ = this.update(cx, |this, cx| {
                    this.core.net.caches().set_library_ids(ids);
                    this.core.net.caches().set_library_playlists(playlists);
                    this.recompute_saved();
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn apply_cached_header(&mut self, cached: &CachedPlaylist) {
        let pid = self.id.clone();
        let title = if !cached.title.is_empty() {
            shown_list_title(&pid, &cached.title)
        } else {
            self.title.clone()
        };
        if !title.is_empty() {
            self.title = title;
        }
        self.description = shown_list_description(&pid, &cached.meta.description);
        self.description_expanded = false;
        self.year = cached.meta.year.clone();
        self.privacy = cached.meta.privacy.clone();
        self.audio_playlist_id = cached.meta.audio_playlist_id.clone();
        if let Some(thumb) = cached.meta.thumbnails.last().filter(|t| !t.is_empty()) {
            self.thumb = Some(thumb.clone());
        }
        self.is_local = local_library::is_local(&pid);
        self.is_album = is_album_id(&pid) || pid.starts_with("FEmusic_library_privately_owned");
        self.is_uploads = pid.starts_with("FEmusic_library_privately_owned") || pid.starts_with("UPLOAD");
        self.is_podcast = playlists::is_podcast(&pid) || playlists::is_podcast(&cached.playlist_id);
        self.author = cached.meta.author_raw.clone();
        if !self.author.is_empty() {
            self.author_text = self
                .author
                .iter()
                .map(|a| if a.name.is_empty() { "Unknown".to_owned() } else { a.name.clone() })
                .collect::<Vec<_>>()
                .join(", ");
        } else {
            let plain = cached.author.trim();
            self.author_text = if plain.is_empty() || plain.starts_with('{') || plain.starts_with('[') {
                String::new()
            } else {
                plain.to_owned()
            };
        }
        let n = cached.tracks.len();
        if pid.starts_with("FEmusic_library_privately_owned") {
            self.kind_label = "Upload".to_owned();
        } else if self.is_album {
            let kind = if is_album_id(&pid) {
                cached.meta.album_type.clone().unwrap_or_else(|| {
                    crate::net::cache::Caches::release_kind(n as u32).to_owned()
                })
            } else {
                "Album".to_owned()
            };
            self.kind_label = kind;
        } else if self.is_podcast {
            self.kind_label = "Podcast".to_owned();
            self.privacy = None;
        } else {
            self.kind_label = cached
                .meta
                .privacy
                .as_deref()
                .map(privacy_label)
                .unwrap_or_else(|| "Playlist".to_owned());
        }
        if pid == "LM" {
            self.title = shown_list_title(&pid, playlists::LIKED_TITLE);
            self.description = shown_list_description(&pid, &cached.meta.description);
            self.kind_label = "Playlist".to_owned();
            self.author.clear();
            self.author_text = "You".to_owned();
        }
        let total = cached
            .meta
            .duration_seconds
            .filter(|s| *s > 0)
            .unwrap_or_else(|| cached.tracks.iter().filter_map(|t| t.duration_seconds).sum());
        self.stats = stats_line(n, total, self.is_podcast);
        let account = self.account_name();
        let owned = playlists::owns_playlist(
            &cached.playlist_id,
            cached.meta.author_raw.first().map(|a| a.name.as_str()),
            cached.meta.collaborators.as_deref(),
            account.as_deref(),
        );
        self.is_owned = owned;
        let authenticated = self.core.net.client().is_authenticated();
        self.is_editable = if self.is_local {
            self.id != local_library::LIKED_ID && owned
        } else {
            authenticated && !self.is_album && owned
        };
        self.recompute_saved();
    }

    fn apply_details(&mut self, id: &str, mut details: PlaylistDetails, cx: &mut Context<Self>) {
        let pid = id.to_owned();
        let is_local = local_library::is_local(&pid);
        let is_upload_album = pid.starts_with("FEmusic_library_privately_owned");
        let is_album = is_album_id(&pid) || is_upload_album;
        let is_podcast = playlists::is_podcast(&pid) || playlists::is_podcast(&details.id);
        let track_len = details.tracks.len();
        let song_count = count_text(track_len, is_podcast);
        let mut display_count = song_count.clone();
        let mut kind_label;
        let mut author_text;
        let mut is_owned = false;
        let authenticated = self.core.net.client().is_authenticated();
        let account = self.account_name();

        self.audio_playlist_id = details.audio_playlist_id.clone();
        self.year = details.year.clone();
        self.author = details.author.clone();
        self.privacy = details.privacy.clone();

        if is_local {
            is_owned = pid != local_library::LIKED_ID;
            author_text = crate::i18n::gettext(local_library::HERE);
            kind_label = "Playlist".to_owned();
            self.author.clear();
            self.privacy = None;
            self.year = None;
        } else if is_upload_album {
            author_text = details
                .author
                .iter()
                .map(|a| a.name.clone())
                .collect::<Vec<_>>()
                .join(", ");
            kind_label = "Upload".to_owned();
        } else if pid == "LM" {
            details.year = None;
            self.year = None;
            author_text = "You".to_owned();
            kind_label = "Playlist".to_owned();
            self.author.clear();
            self.privacy = None;
        } else if is_album {
            let track_count = details.track_count.unwrap_or(track_len as u32);
            let album_type = crate::net::cache::Caches::release_kind(track_count).to_owned();
            self.core.net.caches().set_album_track_count(&pid, track_count);
            is_owned = playlists::is_own_playlist(&details, &pid, account.as_deref());
            author_text = details
                .author
                .iter()
                .map(|a| if a.name.is_empty() { "Unknown".to_owned() } else { a.name.clone() })
                .collect::<Vec<_>>()
                .join(", ");
            kind_label = album_type;
        } else {
            is_owned = playlists::is_own_playlist(&details, &pid, account.as_deref());
            if details.track_count.is_none() && is_inf_id(&pid) {
                display_count = "Infinite".to_owned();
            }
            if is_podcast {
                kind_label = "Podcast".to_owned();
                self.privacy = None;
            } else {
                self.privacy = Some(details.privacy.clone().unwrap_or_else(|| "PUBLIC".to_owned()));
                kind_label = privacy_label(self.privacy.as_deref().unwrap_or(""));
            }
            let unknown = "Unknown";
            author_text = if details.author.is_empty() {
                unknown.to_owned()
            } else {
                details
                    .author
                    .iter()
                    .map(|a| if a.name.is_empty() { unknown.to_owned() } else { a.name.clone() })
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            if author_text.contains(unknown) {
                if let Some(text) = &details.collaborators {
                    author_text = text.strip_prefix("by ").unwrap_or(text).to_owned();
                }
            }
        }

        self.kind_label = kind_label;
        self.author_text = author_text;
        self.is_album = is_album;
        self.is_podcast = is_podcast;
        self.is_local = is_local;
        self.is_uploads = is_upload_album || pid.starts_with("UPLOAD");
        self.header_says_saved = !is_local && details.like_status == LikeStatus::Like;

        let mut title = details.title.clone();
        if pid.len() == 2 && !is_local {
            title = crate::i18n::gettext(&title);
        }
        if title.is_empty() {
            title = if self.title.is_empty() {
                "Unknown Playlist".to_owned()
            } else {
                self.title.clone()
            };
        }
        self.title = title;
        self.description = if pid == "LM" {
            crate::i18n::gettext(playlists::LIKED_DESCRIPTION)
        } else {
            details.description.clone()
        };
        self.description_expanded = false;
        if let Some(thumb) = details.thumbnails.last().filter(|t| !t.is_empty()) {
            self.thumb = Some(thumb.clone());
        }

        let mut tracks = std::mem::take(&mut details.tracks);
        if is_album || is_upload_album {
            if let Some(album_thumb) = self.thumb.clone() {
                for track in &mut tracks {
                    if track.thumb.is_none() {
                        track.thumb = Some(album_thumb.clone());
                    }
                }
            }
        }
        let total_computed: u32 = tracks.iter().filter_map(|t| t.duration_seconds).sum();
        let duration_text = if let Some(secs) = details.duration_seconds.filter(|s| *s > 0) {
            long_duration(secs)
        } else if let Some(dur) = details.duration.clone().filter(|d| !d.is_empty()) {
            dur
        } else if total_computed > 0 {
            long_duration(total_computed)
        } else {
            String::new()
        };
        let mut stats_parts = vec![display_count];
        if !duration_text.is_empty() {
            stats_parts.push(duration_text);
        }
        self.stats = stats_parts.join(" • ");

        let savable = !is_podcast && !is_local && playlists::is_savable(&pid);
        let library_item = if savable {
            let mut card = details.library_card(&pid);
            card.title = self.title.clone();
            Some(card)
        } else {
            None
        };
        self.library_item = library_item;
        if let Some(item) = self.library_item.clone() {
            if !authenticated && self.core.local.refresh_saved(&item) {
                let _ = self.root.update(cx, |root, cx| root.refresh_library(cx));
            }
        }
        self.is_owned = is_owned;
        self.is_editable = if is_local {
            is_owned
        } else {
            authenticated && !is_album && is_owned
        };
        self.recompute_saved();
        self.empty_message = "This playlist has no songs".to_owned();
        self.model.set_tracks(tracks.clone());

        if !is_local && !tracks.is_empty() && !self.is_offline() && !is_virtual_id(&pid) {
            let caches = self.core.net.caches().clone();
            caches.set_cached_tracks(&pid, tracks.clone());
            let entry = CachedPlaylist {
                playlist_id: pid.clone(),
                title: self.title.clone(),
                author: self.author_text.clone(),
                track_count: details.track_count,
                last_synced: String::new(),
                tracks: tracks.clone(),
                meta: CachedMeta {
                    description: details.description.clone(),
                    year: details.year.clone(),
                    privacy: details.privacy.clone(),
                    author_raw: details.author.clone(),
                    collaborators: details.collaborators.clone(),
                    thumbnails: details.thumbnails.clone(),
                    duration_seconds: details.duration_seconds,
                    audio_playlist_id: details.audio_playlist_id.clone(),
                    album_type: details.album_type.clone(),
                },
            };
            self.core.net.spawn(async move {
                let _ = tokio::task::spawn_blocking(move || caches.disk().put(&entry)).await;
            });
        }
    }

    fn apply_raw(&mut self, _id: &str, title: Option<String>, tracks: Vec<Track>) {
        self.loading = false;
        if let Some(title) = title.filter(|t| !t.is_empty()) {
            self.title = title;
        } else if self.title.is_empty() {
            self.title = "Chart Playlist".to_owned();
        }
        self.description.clear();
        self.description_expanded = false;
        self.kind_label = "Playlist".to_owned();
        self.privacy = None;
        self.author.clear();
        self.author_text.clear();
        self.is_album = false;
        self.is_podcast = false;
        self.is_owned = false;
        self.is_editable = false;
        self.header_says_saved = false;
        self.recompute_saved();
        let total: u32 = tracks.iter().filter_map(|t| t.duration_seconds).sum();
        self.stats = stats_line(tracks.len(), total, false);
        self.empty_message = "This playlist has no songs".to_owned();
        self.model.set_tracks(tracks);
    }

    fn recompute_saved(&mut self) {
        if self.is_owned {
            self.is_saved = true;
            return;
        }
        if self.is_local {
            self.is_saved = self.core.local.is_saved(playlists::saved_id(&self.id));
            return;
        }
        if let Some(choice) = self.library_choice {
            self.is_saved = choice;
            return;
        }
        let authenticated = self.core.net.client().is_authenticated();
        let saved_here = !authenticated && self.core.local.is_saved(playlists::saved_id(&self.id));
        let check_id = self.audio_playlist_id.clone().unwrap_or_else(|| self.id.clone());
        let in_account = authenticated
            && (self.header_says_saved
                || self
                    .core
                    .net
                    .caches()
                    .library_ids()
                    .is_some_and(|ids| ids.contains(&check_id) || ids.contains(&self.id)));
        self.is_saved = saved_here || in_account;
    }

    // -- playback ---------------------------------------------------------

    fn all_tracks(&self) -> Vec<Track> {
        self.model
            .fetched
            .iter()
            .filter(|track| !track.video_id.0.is_empty())
            .cloned()
            .collect()
    }

    fn play_queue(
        &mut self,
        mut tracks: Vec<Track>,
        start_index: usize,
        shuffle: bool,
        cx: &mut Context<Self>,
    ) {
        tracks.retain(|track| !track.video_id.0.is_empty());
        if tracks.is_empty() {
            return;
        }
        let mut start = start_index;
        if self.is_offline() {
            let target = if start_index < tracks.len() {
                Some(tracks[start_index].video_id.0.clone())
            } else {
                None
            };
            let filtered: Vec<Track> = tracks
                .into_iter()
                .filter(|track| self.core.downloads.is_downloaded(&track.video_id.0))
                .collect();
            if filtered.is_empty() {
                self.toast("No downloaded songs to play", cx);
                return;
            }
            start = if shuffle {
                usize::MAX
            } else {
                target
                    .and_then(|id| filtered.iter().position(|track| track.video_id.0 == id))
                    .unwrap_or(0)
            };
            tracks = filtered;
        }
        if shuffle {
            start = usize::MAX;
        }
        let source = QueueSource::new(self.queue_id(), self.title.clone());
        self.core
            .player
            .play_tracks(tracks, start, shuffle, Some(source), self.is_infinite());
    }

    fn play_track_now(&mut self, track: &Track, cx: &mut Context<Self>) {
        let vid = track.video_id.0.clone();
        if vid.is_empty() {
            return;
        }
        if self.is_offline() && !self.core.downloads.is_downloaded(&vid) {
            self.toast("This song isn't downloaded", cx);
            return;
        }
        let tracks = self.model.displayed();
        if tracks.is_empty() {
            self.play_queue(vec![track.clone()], 0, false, cx);
            return;
        }
        let index = tracks
            .iter()
            .position(|t| t.video_id == track.video_id)
            .unwrap_or(0);
        self.play_queue(tracks, index, false, cx);
    }

    fn play_displayed_at(&mut self, index: usize, fallback: &Track, cx: &mut Context<Self>) {
        let vid = fallback.video_id.0.clone();
        if vid.is_empty() {
            return;
        }
        if self.is_offline() && !self.core.downloads.is_downloaded(&vid) {
            self.toast("This song isn't downloaded", cx);
            return;
        }
        let tracks = self.model.displayed();
        if tracks.is_empty() {
            self.play_queue(vec![fallback.clone()], 0, false, cx);
            return;
        }
        let start = if tracks
            .get(index)
            .is_some_and(|track| track.video_id == fallback.video_id)
        {
            index
        } else {
            tracks
                .iter()
                .position(|track| track.video_id == fallback.video_id)
                .unwrap_or(0)
        };
        self.play_queue(tracks, start, false, cx);
    }

    fn play_all(&mut self, shuffle: bool, cx: &mut Context<Self>) {
        let tracks = self.model.displayed();
        if tracks.is_empty() {
            return;
        }
        self.play_queue(tracks, 0, shuffle, cx);
    }

    fn play_selected(&mut self, cx: &mut Context<Self>) {
        let tracks = self.model.selected_tracks();
        if tracks.is_empty() {
            return;
        }
        self.play_queue(tracks, 0, false, cx);
    }

    fn play_all_next(&mut self, cx: &mut Context<Self>) {
        let tracks = self.all_tracks();
        if tracks.is_empty() {
            return;
        }
        let n = tracks.len();
        self.core.player.add_to_queue(tracks, true);
        self.toast(tracks_next_toast(n), cx);
        cx.notify();
    }

    fn add_all_to_queue(&mut self, cx: &mut Context<Self>) {
        let tracks = self.all_tracks();
        if tracks.is_empty() {
            return;
        }
        let n = tracks.len();
        self.core.player.add_to_queue(tracks, false);
        self.toast(added_to_queue_toast(n), cx);
        cx.notify();
    }

    fn queue_tracks(&mut self, tracks: Vec<Track>, play_next: bool, cx: &mut Context<Self>) {
        let tracks: Vec<Track> = tracks
            .into_iter()
            .filter(|t| !t.video_id.0.is_empty())
            .collect();
        if tracks.is_empty() {
            return;
        }
        let n = tracks.len();
        self.core.player.add_to_queue(tracks, play_next);
        if play_next {
            self.toast(tracks_next_toast(n), cx);
        } else {
            self.toast(added_to_queue_toast(n), cx);
        }
    }

    fn download_tracks(&mut self, tracks: Vec<Track>, cx: &mut Context<Self>) {
        let tracks: Vec<Track> = tracks
            .into_iter()
            .filter(|t| !t.video_id.0.is_empty())
            .collect();
        if tracks.is_empty() {
            return;
        }
        if self.is_offline() {
            self.toast("Downloads need an internet connection", cx);
            return;
        }
        self.core
            .downloads
            .queue_tracks(tracks, &self.title, &self.id);
    }

    fn download_all(&mut self, cx: &mut Context<Self>) {
        let tracks = self.all_tracks();
        if tracks.is_empty() {
            return;
        }
        self.download_tracks(tracks, cx);
    }

    fn set_like(&mut self, track: &Track, status: LikeStatus) {
        self.model.update_like(&track.video_id.0, status);
        self.core
            .player
            .rate(track.video_id.clone(), status, Some(track.clone()));
    }

    fn toggle_selection(&mut self, video_id: &str) {
        let on = !self.model.is_selected(video_id);
        self.model.select(video_id, on);
    }

    fn toggle_multi_select(&mut self) {
        self.multi_select = !self.multi_select;
        self.model.clear_selection();
    }

    fn cancel_multi_select(&mut self) {
        self.multi_select = false;
        self.model.clear_selection();
    }

    fn select_all_visible(&mut self) {
        let visible = self.model.displayed();
        self.model.select_visible(&visible);
    }

    // -- sorting ----------------------------------------------------------

    fn set_sort(&mut self, kind: SortKind, cx: &mut Context<Self>) {
        self.model.sort = kind;
        self.render_limit = INITIAL_RENDER_LIMIT;
        if kind.needs_metric() && !self.model.has_metric(kind) {
            self.fetch_sort_metric(kind, cx);
        }
        cx.notify();
    }

    fn fetch_sort_metric(&mut self, kind: SortKind, cx: &mut Context<Self>) {
        if self.is_offline() {
            self.sort_metric_unavailable(kind, true, cx);
            return;
        }
        let pid = self.id.clone();
        if pid.is_empty()
            || self.is_virtual()
            || self.is_local
            || matches!(pid.as_str(), "DOWNLOADS" | "UPLOADS" | "HISTORY")
        {
            self.sort_metric_unavailable(kind, false, cx);
            return;
        }
        self.metric_loading = true;
        cx.notify();
        let api = self.core.net.client().api();
        let http = self.core.net.client().http().clone();
        let auth = self.core.net.client().media_auth();
        let caches = self.core.net.caches().clone();
        let id_c = pid.clone();
        let handle = self.core.net.spawn(async move {
            let browse_id = if id_c.starts_with("VL") {
                id_c.clone()
            } else {
                format!("VL{id_c}")
            };
            let cache_kind = kind.metric_kind();
            if let Some(cached) = caches.sort_metric(cache_kind, &browse_id) {
                return cached;
            }
            let metric = if kind == SortKind::Views {
                playlists::playlist_view_counts(&http, auth.as_ref(), &id_c).await
            } else {
                let browse: &dyn crate::net::browse::Browse = &*api;
                playlists::playlist_added_dates(browse, &id_c).await
            };
            let metric = metric.unwrap_or_default();
            if !metric.is_empty() {
                caches.set_sort_metric(cache_kind, &browse_id, metric.clone());
            }
            metric
        });
        cx.spawn(async move |this, cx| {
            let metric = handle.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.metric_loading = false;
                if this.id != pid {
                    return;
                }
                if metric.is_empty() {
                    this.sort_metric_unavailable(kind, false, cx);
                    cx.notify();
                    return;
                }
                this.model.set_metric(kind, metric.clone());
                if this.model.sort == kind {
                    this.render_limit = INITIAL_RENDER_LIMIT;
                    this.warn_partial_sort_metric(kind, &metric, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn warn_partial_sort_metric(&self, kind: SortKind, metric: &SortMetric, cx: &mut Context<Self>) {
        let ids: HashSet<&str> = self
            .model
            .fetched
            .iter()
            .map(|t| t.video_id.as_str())
            .filter(|id| !id.is_empty())
            .collect();
        let total = ids.len();
        let ranked = ids.iter().filter(|id| metric.contains_key(**id)).count();
        if total == 0 || ranked as f64 >= total as f64 * 0.9 {
            return;
        }
        let message = if kind == SortKind::Views {
            format!("Only {ranked} of {total} songs have view counts — the rest stay at the end")
        } else {
            format!("Only {ranked} of {total} songs have add dates — the rest stay at the end")
        };
        self.toast(message, cx);
    }

    fn sort_metric_unavailable(&mut self, kind: SortKind, offline: bool, cx: &mut Context<Self>) {
        let message = match (kind == SortKind::Views, offline) {
            (true, true) => "View counts need an internet connection",
            (true, false) => "View counts aren't available for this list",
            (false, true) => "Add dates need an internet connection",
            (false, false) => "Add dates aren't available for this list",
        };
        self.toast(message, cx);
        self.metric_loading = false;
        if self.model.sort == kind {
            self.model.sort = SortKind::Default;
        }
        self.render_limit = INITIAL_RENDER_LIMIT;
        cx.notify();
    }

    // -- library save -----------------------------------------------------

    fn can_save(&self) -> bool {
        if self.is_owned
            || self.is_local
            || self.is_virtual()
            || self.is_podcast
            || self.id.is_empty()
            || !playlists::is_savable(&self.id)
        {
            return false;
        }
        if self.core.net.client().is_authenticated() {
            true
        } else {
            self.library_item.is_some() || is_album_id(&self.id)
        }
    }

    fn toggle_saved(&mut self, cx: &mut Context<Self>) {
        if !self.can_save() || self.is_owned || self.is_local || self.is_virtual() {
            return;
        }
        let saving = !self.is_saved;
        let pid = self.audio_playlist_id.clone().unwrap_or_else(|| self.id.clone());
        let authenticated = self.core.net.client().is_authenticated();
        if !authenticated {
            let Some(item) = self.library_item.clone() else {
                return;
            };
            let current = MediaItem { title: self.title.clone(), ..item };
            self.core.local.set_saved(&current, saving);
            self.is_saved = saving;
            self.library_choice = Some(saving);
            self.toast(if saving { "Saved to library" } else { "Removed from library" }, cx);
            let _ = self.root.update(cx, |root, cx| root.refresh_library(cx));
            cx.notify();
            return;
        }
        let was = (self.is_saved, self.header_says_saved, self.library_choice);
        let known_as = vec![pid.clone(), self.id.clone()];
        let is_album = self.is_album;
        self.is_saved = saving;
        self.header_says_saved = saving;
        self.library_choice = Some(saving);
        self.core.net.caches().mark_library(&known_as, is_album, saving);
        cx.notify();
        let api = self.core.net.client().api();
        let rating = if saving { LikeStatus::Like } else { LikeStatus::Indifferent };
        let pid_c = pid.clone();
        let handle = self
            .core
            .net
            .spawn(async move { playlists::rate_playlist(&*api, &pid_c, rating).await });
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(())) => {
                        this.toast(if saving { "Saved to library" } else { "Removed from library" }, cx);
                        let _ = this.root.update(cx, |root, cx| root.refresh_library(cx));
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(%err, "rate playlist failed");
                        this.is_saved = was.0;
                        this.header_says_saved = was.1;
                        this.library_choice = was.2;
                        this.core.net.caches().mark_library(&known_as, is_album, was.0);
                        this.toast(if saving { "Failed to save" } else { "Failed to remove" }, cx);
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    // -- mutations --------------------------------------------------------

    fn remove_selected(&mut self, cx: &mut Context<Self>) {
        let tracks = self.model.selected_tracks();
        if tracks.is_empty() {
            return;
        }
        self.remove_tracks(tracks, cx);
    }

    fn remove_tracks(&mut self, tracks: Vec<Track>, cx: &mut Context<Self>) {
        if tracks.is_empty() {
            return;
        }
        if self.is_local {
            let ids: Vec<String> = tracks
                .iter()
                .map(|t| t.video_id.0.clone())
                .filter(|id| !id.is_empty())
                .collect();
            if self.id == local_library::LIKED_ID {
                for id in &ids {
                    self.core
                        .player
                        .set_like_status(VideoId(id.clone()), LikeStatus::Indifferent);
                }
            } else {
                self.core.local.remove_tracks(&self.id, &ids);
            }
            let remove_set: HashSet<String> = ids.into_iter().collect();
            self.model.remove(|track| remove_set.contains(&track.video_id.0));
            self.model.clear_selection();
            self.recompute_stats();
            let n = tracks.len();
            self.toast(format!("Removed {n} track{}", if n == 1 { "" } else { "s" }), cx);
            let _ = self.root.update(cx, |root, cx| root.refresh_library(cx));
            cx.notify();
            return;
        }
        if !self.is_owned {
            return;
        }
        let items: Vec<(String, String)> = tracks
            .iter()
            .filter_map(|track| {
                let set_id = track.set_video_id.clone()?;
                Some((track.video_id.0.clone(), set_id))
            })
            .filter(|(video_id, _)| !video_id.is_empty())
            .collect();
        if items.is_empty() {
            return;
        }
        let count = items.len();
        let api = self.core.net.client().api();
        let id = self.id.clone();
        let handle = self.core.net.spawn(async move {
            playlists::remove_playlist_items(&*api, &id, &items).await
        });
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(())) => {
                        this.invalidate_cache();
                        this.toast(format!("Removed {count} track{}", if count == 1 { "" } else { "s" }), cx);
                        this.load(cx, true);
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(%err, "remove failed");
                        this.toast("Failed to remove tracks", cx);
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_track_by_entity_id(&mut self, entity_id: &str) {
        self.model
            .remove(|track| track.entity_id.as_deref() == Some(entity_id));
        self.recompute_stats();
    }

    fn recompute_stats(&mut self) {
        let total: u32 = self
            .model
            .fetched
            .iter()
            .filter_map(|t| t.duration_seconds)
            .sum();
        let n = self.model.fetched.len();
        if self.is_downloads_page() {
            self.stats = download_stats(n, total);
        } else if self.is_uploads_page() && self.is_virtual() {
            self.stats = upload_stats(n, total);
        } else {
            self.stats = stats_line(n, total, self.is_podcast);
        }
    }

    fn confirm_delete_upload(
        &mut self,
        entity_id: String,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let body = format!("Are you sure you want to delete \"{title}\"?\nThis cannot be undone.");
        let page = cx.weak_entity();
        account_dialogs::confirm(
            window,
            cx,
            "Delete Upload?",
            &body,
            "Delete",
            true,
            move |_window, app| {
                let page = page.clone();
                let _ = page.update(app, |this, cx| {
                    this.delete_upload_now(entity_id.clone(), title.clone(), cx);
                });
            },
        );
    }

    fn delete_upload_now(&mut self, entity_id: String, title: String, cx: &mut Context<Self>) {
        let api = self.core.net.client().api();
        let eid = entity_id.clone();
        let handle = self.core.net.spawn(async move {
            uploads::delete_entity(&*api, &eid).await
        });
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(())) => {
                        this.remove_track_by_entity_id(&entity_id);
                        this.toast(format!("Deleted {title}"), cx);
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(%err, "delete upload failed");
                        this.toast("Failed to delete the upload", cx);
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_metadata(&mut self, video_id: String, cx: &mut Context<Self>) {
        if video_id.is_empty() {
            return;
        }
        if self.is_offline() {
            self.toast("Failed to refresh metadata", cx);
            return;
        }
        self.toast("Refreshing metadata...", cx);
        let core = self.core.clone();
        let root = self.root.clone();
        let api = core.net.client().api();
        let vid = video_id.clone();
        let handle = core.net.spawn(async move {
            playlists::get_watch_playlist(&*api, Some(vid.as_str()), None, 1, false).await
        });
        cx.spawn(async move |_this, cx| {
            match handle.await {
                Ok(Ok(watch)) => {
                    if let Some(fresh) = watch.tracks.into_iter().next().map(|item| item.track) {
                        core.player.refresh_track_metadata(&fresh);
                        let _ = root.update(cx, |root, cx| root.toast("Metadata refreshed", cx));
                    } else {
                        let _ = root.update(cx, |root, cx| root.toast("No metadata found", cx));
                    }
                }
                Ok(Err(err)) => {
                    tracing::warn!(%err, "refresh metadata failed");
                    let _ = root.update(cx, |root, cx| root.toast("Failed to refresh metadata", cx));
                }
                Err(_) => {}
            }
        })
        .detach();
    }

    fn invalidate_cache(&self) {
        if self.is_local || self.is_virtual() {
            return;
        }
        self.core.net.caches().drop_cached_tracks(&self.id);
        let caches = self.core.net.caches().clone();
        let id = self.id.clone();
        self.core.net.spawn(async move {
            let _ = tokio::task::spawn_blocking(move || caches.disk().invalidate(&id)).await;
        });
    }

    fn confirm_remove_downloads_for(
        &mut self,
        ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<String> = ids.into_iter().filter(|id| !id.is_empty()).collect();
        if ids.is_empty() {
            return;
        }
        let n = ids.len();
        let title = if n == 1 { "Remove Download?" } else { "Remove Downloads?" };
        let body = if n == 1 {
            "Remove this download? The file will be deleted from disk.".to_owned()
        } else {
            format!("Remove {n} downloads? The files will be deleted from disk.")
        };
        let ok_label = if n == 1 { "Remove" } else { "Remove All" };
        let core = self.core.clone();
        let root = self.root.clone();
        let page = cx.weak_entity();
        let ids_for_ok = ids.clone();
        account_dialogs::confirm(window, cx, title, &body, ok_label, true, move |_window, app| {
            for id in &ids_for_ok {
                core.downloads.delete(id);
            }
            let n = ids_for_ok.len();
            let msg = if n == 1 {
                "Download removed".to_owned()
            } else {
                format!("Removed {n} Downloads")
            };
            let _ = root.update(app, |root, cx| root.toast(msg, cx));
            let page = page.clone();
            let _ = page.update(app, |this, cx| {
                if this.is_downloads_page() {
                    this.reload_downloads(cx);
                } else {
                    cx.notify();
                }
            });
        });
    }

    fn remove_all_downloads(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<String> = self
            .all_tracks()
            .into_iter()
            .map(|t| t.video_id.0)
            .filter(|id| self.core.downloads.is_downloaded(id))
            .collect();
        if ids.is_empty() {
            self.toast("Nothing here is downloaded", cx);
            return;
        }
        self.confirm_remove_downloads_for(ids, window, cx);
    }

    fn confirm_delete_playlist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.title.clone();
        let body = format!("Are you sure you want to delete \"{title}\"?\nThis action cannot be undone.");
        let page = cx.weak_entity();
        account_dialogs::confirm(
            window,
            cx,
            "Delete Playlist?",
            &body,
            "Delete",
            true,
            move |_window, app| {
                let page = page.clone();
                let _ = page.update(app, |this, cx| this.delete_playlist_confirm(cx));
            },
        );
    }

    fn delete_playlist_confirm(&mut self, cx: &mut Context<Self>) {
        let id = self.id.clone();
        if self.is_local {
            if id != local_library::LIKED_ID {
                self.core.local.delete(&id);
            }
            self.toast("Playlist deleted", cx);
            let root = self.root.clone();
            let _ = root.update(cx, |root, cx| {
                root.refresh_library(cx);
                root.go_back(cx);
            });
            return;
        }
        if !self.is_owned {
            return;
        }
        self.loading = true;
        cx.notify();
        let api = self.core.net.client().api();
        let id_c = id.clone();
        let handle = self.core.net.spawn(async move { playlists::delete_playlist(&*api, &id_c).await });
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Ok(())) => {
                        this.invalidate_cache();
                        this.core.net.caches().clear_library_ids();
                        this.toast("Playlist deleted", cx);
                        let _ = this.root.update(cx, |root, cx| {
                            root.refresh_library(cx);
                            root.go_back(cx);
                        });
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(%err, "failed to delete playlist");
                        this.toast("Failed to delete the playlist", cx);
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toast(&self, message: impl Into<String>, cx: &mut Context<Self>) {
        let message = message.into();
        let _ = self.root.update(cx, |root, cx| root.toast(message, cx));
    }

    fn cover_url(&self) -> String {
        if self.is_local {
            if let Some(path) = self.core.paths.local_playlist_cover(&self.title) {
                if path.is_file() {
                    return path.to_string_lossy().into_owned();
                }
            }
        }
        self.thumb.clone().unwrap_or_default()
    }

    // -- menus ------------------------------------------------------------

    fn song_menu(
        &self,
        track: &Track,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let page = cx.weak_entity();
        let core = self.core.clone();
        let root = self.root.clone();
        let track = track.clone();
        let video_id = track.video_id.0.clone();
        let multi = self.multi_select;
        let has_selection = multi
            && self.model.has_selection()
            && self.model.is_selected(&track.video_id.0);
        let selected_tracks = if has_selection {
            self.model.selected_tracks()
        } else {
            Vec::new()
        };
        let action_tracks = if has_selection {
            selected_tracks.clone()
        } else {
            vec![track.clone()]
        };
        let action_count = action_tracks.len();
        let is_selected = self.model.is_selected(&track.video_id.0);
        let is_owned = self.is_owned;
        let is_local = self.is_local;
        let is_uploads = self.is_uploads || self.is_uploads_page();
        let is_offline = self.is_offline();
        let downloaded = self.core.downloads.is_downloaded(&video_id);
        let queued = self.core.downloads.is_queued(&video_id);
        let like_status = track.like_status;
        let artist = track.artists.iter().find_map(|a| {
            a.id.clone()
                .filter(|id| !id.is_empty())
                .map(|id| (id, a.name.clone()))
        });
        let album = track.album.clone();
        let entity_id = track.entity_id.clone();
        let upload_title = if track.title.is_empty() {
            "this song".to_owned()
        } else {
            track.title.clone()
        };
        let can_remove_single = is_local || track.set_video_id.is_some();
        let show_remove =
            is_owned && ((has_selection && !selected_tracks.is_empty()) || (!has_selection && can_remove_single));
        let remove_tracks_for_menu = action_tracks.clone();
        let remove_label = if has_selection {
            format!("Remove {} from Playlist", selected_tracks.len())
        } else {
            "Remove from Playlist".to_owned()
        };
        let add_label = if action_count > 1 {
            format!("Add {} to Playlist…", action_count)
        } else {
            "Add to Playlist…".to_owned()
        };
        let play_next_label = if action_count > 1 {
            format!("Play {} Next", action_count)
        } else {
            "Play Next".to_owned()
        };
        let queue_label = if action_count > 1 {
            format!("Add {} to Queue", action_count)
        } else {
            "Add to Queue".to_owned()
        };
        let download_label = if downloaded {
            if action_count > 1 {
                format!("Remove {} Downloads", action_count)
            } else {
                "Remove Download".to_owned()
            }
        } else if action_count > 1 {
            format!("Download {} Songs", action_count)
        } else if queued {
            "Queued for Download".to_owned()
        } else {
            "Download".to_owned()
        };
        let link = if video_id.is_empty() {
            String::new()
        } else {
            format!("https://music.youtube.com/watch?v={video_id}")
        };

        move |mut menu, _window, _cx| {
            {
                let page = page.clone();
                let track = track.clone();
                menu = menu.item(
                    PopupMenuItem::new("Play")
                        .icon(IconName::Play)
                        .on_click(move |_, _, cx| {
                            if let Some(page) = page.upgrade() {
                                let _ = page.update(cx, |this, cx| {
                                    this.play_track_now(&track, cx);
                                    cx.notify();
                                });
                            }
                        }),
                );
            }
            {
                let page = page.clone();
                let tracks = action_tracks.clone();
                let label = play_next_label.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .icon(IconName::ListStart)
                        .on_click(move |_, _, cx| {
                            if let Some(page) = page.upgrade() {
                                let tracks = tracks.clone();
                                let _ = page.update(cx, |this, cx| {
                                    this.queue_tracks(tracks, true, cx);
                                    cx.notify();
                                });
                            }
                        }),
                );
            }
            {
                let page = page.clone();
                let tracks = action_tracks.clone();
                let label = queue_label.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .icon(IconName::ListPlus)
                        .on_click(move |_, _, cx| {
                            if let Some(page) = page.upgrade() {
                                let tracks = tracks.clone();
                                let _ = page.update(cx, |this, cx| {
                                    this.queue_tracks(tracks, false, cx);
                                    cx.notify();
                                });
                            }
                        }),
                );
            }
            menu = menu.separator();
            if let Some((artist_id, artist_name)) = artist.clone() {
                let root = root.clone();
                menu = menu.item(
                    PopupMenuItem::new("Go to Artist")
                        .icon(IconName::CircleUser)
                        .on_click(move |_, _, cx| {
                            let id = artist_id.clone();
                            let name = artist_name.clone();
                            let _ = root.update(cx, |root, cx| root.open_artist(Some(id), name, cx));
                        }),
                );
            }
            if let Some(album) = album.clone().filter(|a| a.id.as_deref().is_some_and(|id| !id.is_empty())) {
                let album_id = album.id.clone().unwrap_or_default();
                let album_name = album.name.clone();
                let root = root.clone();
                menu = menu.item(
                    PopupMenuItem::new("Go to Album")
                        .icon(IconName::Disc3)
                        .on_click(move |_, _, cx| {
                            let id = album_id.clone();
                            let name = album_name.clone();
                            let _ = root.update(cx, |root, cx| root.open_playlist(id, name, None, true, cx));
                        }),
                );
            }
            if !is_offline && !video_id.is_empty() {
                let page = page.clone();
                let vid = video_id.clone();
                let seed = track.title.clone();
                menu = menu.item(
                    PopupMenuItem::new("Start Radio")
                        .icon(IconName::Radio)
                        .on_click(move |_, _, cx| {
                            if let Some(page) = page.upgrade() {
                                let vid = vid.clone();
                                let seed = seed.clone();
                                let _ = page.update(cx, |this, cx| {
                                    this.core.player.start_radio(Some(vid), None, &seed);
                                    this.toast("Starting radio...", cx);
                                    cx.notify();
                                });
                            }
                        }),
                );
            }
            {
                let core = core.clone();
                let root = root.clone();
                let tracks = action_tracks.clone();
                let label = add_label.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .icon(IconName::ListPlus)
                        .on_click(move |_, window, cx| {
                            playlist_dialogs::open_add_to_playlist(
                                core.clone(),
                                root.clone(),
                                tracks.clone(),
                                window,
                                cx,
                            );
                        }),
                );
            }
            {
                let page = page.clone();
                let track_for_like = track.clone();
                let label = if like_status == LikeStatus::Like { "Remove Like" } else { "Like" };
                let next = if like_status == LikeStatus::Like { LikeStatus::Indifferent } else { LikeStatus::Like };
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .icon(IconName::Heart)
                        .on_click(move |_, _, cx| {
                            if let Some(page) = page.upgrade() {
                                let track = track_for_like.clone();
                                let _ = page.update(cx, |this, cx| {
                                    this.set_like(&track, next);
                                    cx.notify();
                                });
                            }
                        }),
                );
            }
            {
                let page = page.clone();
                let track_for_like = track.clone();
                let label = if like_status == LikeStatus::Dislike { "Remove Dislike" } else { "Dislike" };
                let next = if like_status == LikeStatus::Dislike { LikeStatus::Indifferent } else { LikeStatus::Dislike };
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .icon(IconName::ThumbsDown)
                        .on_click(move |_, _, cx| {
                            if let Some(page) = page.upgrade() {
                                let track = track_for_like.clone();
                                let _ = page.update(cx, |this, cx| {
                                    this.set_like(&track, next);
                                    cx.notify();
                                });
                            }
                        }),
                );
            }
            if downloaded {
                let page = page.clone();
                let ids: Vec<String> = action_tracks
                    .iter()
                    .map(|t| t.video_id.0.clone())
                    .filter(|id| !id.is_empty())
                    .collect();
                let label = download_label.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .icon(IconName::Trash)
                        .on_click(move |_, window, cx| {
                            if let Some(page) = page.upgrade() {
                                let ids = ids.clone();
                                let _ = page.update(cx, |this, cx| {
                                    this.confirm_remove_downloads_for(ids, window, cx);
                                });
                            }
                        }),
                );
            } else {
                let page = page.clone();
                let tracks = action_tracks.clone();
                let label = download_label.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .icon(IconName::Download)
                        .disabled(queued)
                        .on_click(move |_, _, cx| {
                            if let Some(page) = page.upgrade() {
                                let tracks = tracks.clone();
                                let _ = page.update(cx, |this, cx| {
                                    this.download_tracks(tracks, cx);
                                    cx.notify();
                                });
                            }
                        }),
                );
            }
            if !is_offline && !video_id.is_empty() {
                let page = page.clone();
                let vid = video_id.clone();
                menu = menu.item(
                    PopupMenuItem::new("Refresh Metadata")
                        .icon(IconName::RefreshCw)
                        .on_click(move |_, _, cx| {
                            if let Some(page) = page.upgrade() {
                                let vid = vid.clone();
                                let _ = page.update(cx, |this, cx| this.refresh_metadata(vid, cx));
                            }
                        }),
                );
            }
            if !link.is_empty() {
                let root = root.clone();
                let link_c = link.clone();
                menu = menu.item(
                    PopupMenuItem::new("Copy Link")
                        .icon(IconName::Link)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(link_c.clone()));
                            let _ = root.update(cx, |root, cx| root.toast("Link copied", cx));
                        }),
                );
            }
            menu = menu.separator();
            if multi {
                let page = page.clone();
                let vid = video_id.clone();
                let label = if is_selected { "Deselect This" } else { "Select This" };
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .icon(IconName::Check)
                        .on_click(move |_, _, cx| {
                            if let Some(page) = page.upgrade() {
                                let vid = vid.clone();
                                let _ = page.update(cx, |this, cx| {
                                    this.toggle_selection(&vid);
                                    cx.notify();
                                });
                            }
                        }),
                );
            }
            if show_remove {
                let page = page.clone();
                let tracks = remove_tracks_for_menu.clone();
                let label = remove_label.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .icon(IconName::Minus)
                        .danger()
                        .on_click(move |_, _, cx| {
                            if let Some(page) = page.upgrade() {
                                let tracks = tracks.clone();
                                let _ = page.update(cx, |this, cx| {
                                    this.remove_tracks(tracks, cx);
                                    cx.notify();
                                });
                            }
                        }),
                );
            }
            if is_uploads {
                if let Some(entity_id) = entity_id.clone() {
                    let page = page.clone();
                    let eid = entity_id.clone();
                    let title = upload_title.clone();
                    menu = menu.item(
                        PopupMenuItem::new("Delete Upload")
                            .icon(IconName::Trash)
                            .danger()
                            .on_click(move |_, window, cx| {
                                if let Some(page) = page.upgrade() {
                                    let eid = eid.clone();
                                    let title = title.clone();
                                    let _ = page.update(cx, |this, cx| {
                                        this.confirm_delete_upload(eid, title, window, cx);
                                    });
                                }
                            }),
                    );
                }
            }
            menu
        }
    }

    fn more_menu(
        &self,
        page: WeakEntity<Self>,
        core: CoreRef,
        root: Entity<AppRoot>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let page_id = self.id.clone();
        let title = self.title.clone();
        let is_local = self.is_local;
        let is_virtual = self.is_virtual();
        let is_owned = self.is_owned;
        let is_editable = self.is_editable;
        let is_album = self.is_album;
        let audio_playlist_id = self.audio_playlist_id.clone();
        let all_tracks = self.all_tracks();
        let has_tracks = !all_tracks.is_empty();
        let offline = self.is_offline();
        let link = if !is_local && !is_virtual {
            yt_music_link(&page_id, is_album, audio_playlist_id.as_deref())
        } else {
            String::new()
        };
        let radio_base = audio_playlist_id.clone().unwrap_or_else(|| page_id.clone());
        let radio_id = if radio_base.is_empty() {
            String::new()
        } else if radio_base.starts_with("RDAMPL") {
            radio_base
        } else {
            format!("RDAMPL{radio_base}")
        };

        move |mut menu, _window, _cx| {
            {
                let page = page.clone();
                menu = menu.item(
                    PopupMenuItem::new("Play Next")
                        .icon(IconName::ListStart)
                        .disabled(!has_tracks)
                        .on_click(move |_, _, cx| {
                            if let Some(page) = page.upgrade() {
                                let _ = page.update(cx, |this, cx| this.play_all_next(cx));
                            }
                        }),
                );
            }
            {
                let page = page.clone();
                menu = menu.item(
                    PopupMenuItem::new("Add to Queue")
                        .icon(IconName::ListPlus)
                        .disabled(!has_tracks)
                        .on_click(move |_, _, cx| {
                            if let Some(page) = page.upgrade() {
                                let _ = page.update(cx, |this, cx| this.add_all_to_queue(cx));
                            }
                        }),
                );
            }
            {
                let core = core.clone();
                let root = root.clone();
                let tracks = all_tracks.clone();
                menu = menu.item(
                    PopupMenuItem::new("Add all to Playlist…")
                        .icon(IconName::ListPlus)
                        .disabled(!has_tracks)
                        .on_click(move |_, window, cx| {
                            playlist_dialogs::open_add_to_playlist(
                                core.clone(),
                                root.clone(),
                                tracks.clone(),
                                window,
                                cx,
                            );
                        }),
                );
            }
            if !offline && !is_virtual && !radio_id.is_empty() {
                let page = page.clone();
                let rid = radio_id.clone();
                let title_c = title.clone();
                menu = menu.item(
                    PopupMenuItem::new("Start Radio")
                        .icon(IconName::Radio)
                        .on_click(move |_, _, cx| {
                            if let Some(page) = page.upgrade() {
                                let rid = rid.clone();
                                let title_c = title_c.clone();
                                let _ = page.update(cx, |this, cx| {
                                    this.core.player.start_radio(None, Some(rid), &title_c);
                                    this.toast("Starting radio...", cx);
                                    cx.notify();
                                });
                            }
                        }),
                );
            }
            if !link.is_empty() {
                let root = root.clone();
                let link_c = link.clone();
                menu = menu.item(
                    PopupMenuItem::new("Copy Link")
                        .icon(IconName::Link)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(link_c.clone()));
                            let _ = root.update(cx, |root, cx| root.toast("Link copied", cx));
                        }),
                );
            }
            {
                let page = page.clone();
                menu = menu.item(
                    PopupMenuItem::new("Download All")
                        .icon(IconName::Download)
                        .disabled(!has_tracks)
                        .on_click(move |_, _, cx| {
                            if let Some(page) = page.upgrade() {
                                let _ = page.update(cx, |this, cx| {
                                    this.download_all(cx);
                                    cx.notify();
                                });
                            }
                        }),
                );
            }
            {
                let page = page.clone();
                menu = menu.item(
                    PopupMenuItem::new("Remove All Downloads")
                        .icon(IconName::Trash)
                        .on_click(move |_, window, cx| {
                            if let Some(page) = page.upgrade() {
                                let _ = page.update(cx, |this, cx| {
                                    this.remove_all_downloads(window, cx);
                                });
                            }
                        }),
                );
            }
            if is_editable || is_owned {
                menu = menu.separator();
            }
            if is_editable {
                let page = page.clone();
                let core = core.clone();
                let root = root.clone();
                menu = menu.item(
                    PopupMenuItem::new("Edit Playlist")
                        .icon(IconName::Pencil)
                        .on_click(move |_, window, cx| {
                            if let Some(page) = page.upgrade() {
                                playlist_dialogs::open_edit_playlist(
                                    core.clone(),
                                    root.clone(),
                                    page,
                                    window,
                                    cx,
                                );
                            }
                        }),
                );
            }
            if is_owned {
                let page = page.clone();
                menu = menu.item(
                    PopupMenuItem::new("Delete Playlist")
                        .icon(IconName::Trash)
                        .danger()
                        .on_click(move |_, window, cx| {
                            if let Some(page) = page.upgrade() {
                                let _ = page.update(cx, |this, cx| {
                                    this.confirm_delete_playlist(window, cx);
                                });
                            }
                        }),
                );
            }
            menu
        }
    }

    // -- rendering --------------------------------------------------------

    fn person_links(
        &self,
        artists: &[Person],
        fallback: &str,
        theme: &AppTheme,
        prefix: &str,
        font_size: f32,
    ) -> Div {
        let mut row = div()
            .h_flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .text_size(px(font_size))
            .text_color(theme.dim_fg);
        if artists.is_empty() {
            if !fallback.is_empty() {
                row = row.child(div().child(fallback.to_owned()));
            }
            return row;
        }
        for (i, person) in artists.iter().enumerate() {
            if i > 0 {
                row = row.child(div().flex_none().child(", "));
            }
            let name = if person.name.is_empty() {
                "Unknown".to_owned()
            } else {
                person.name.clone()
            };
            if let Some(artist_id) = person.id.clone().filter(|id| !id.is_empty()) {
                let root = self.root.clone();
                let click_name = name.clone();
                let hover = theme.accent_text;
                row = row.child(
                    div()
                        .id(format!("{prefix}-{i}"))
                        .flex_none()
                        .max_w(px(260.))
                        .truncate()
                        .cursor_pointer()
                        .hover(move |style| style.text_color(hover))
                        .on_click(move |_, _, cx| {
                            let id = artist_id.clone();
                            let name = click_name.clone();
                            let _ = root.update(cx, |root, cx| root.open_artist(Some(id), name, cx));
                        })
                        .child(name),
                );
            } else {
                row = row.child(div().flex_none().max_w(px(260.)).truncate().child(name));
            }
        }
        row
    }

    fn artist_line(&self, track: &Track, theme: &AppTheme, prefix: &str) -> Div {
        let artists: Vec<Person> = if track.artists.is_empty() {
            if track.artist.is_empty() {
                Vec::new()
            } else {
                vec![Person { name: track.artist.clone(), id: None }]
            }
        } else {
            track.artists.clone()
        };
        let mut line = self.person_links(&artists, &track.artist, theme, prefix, 12.5);
        if let Some(album) = track.album.as_ref().filter(|a| !a.name.is_empty()) {
            line = line.child(div().flex_none().child(" • "));
            if let Some(album_id) = album.id.clone().filter(|id| !id.is_empty()) {
                let root = self.root.clone();
                let album_name = album.name.clone();
                let hover = theme.accent_text;
                line = line.child(
                    div()
                        .id(format!("{prefix}-album"))
                        .flex_none()
                        .max_w(px(220.))
                        .truncate()
                        .cursor_pointer()
                        .hover(move |style| style.text_color(hover))
                        .on_click(move |_, _, cx| {
                            let id = album_id.clone();
                            let name = album_name.clone();
                            let _ = root.update(cx, |root, cx| root.open_playlist(id, name, None, true, cx));
                        })
                        .child(album.name.clone()),
                );
            } else {
                line = line.child(div().flex_none().max_w(px(220.)).truncate().child(album.name.clone()));
            }
        }
        line
    }

    fn render_header(&self, theme: &AppTheme, cx: &mut Context<Self>) -> Div {
        let page = cx.weak_entity();
        let core = self.core.clone();
        let root = self.root.clone();
        let cover_url = self.cover_url();
        let copy_cover_url = self.thumb.clone().filter(|u| !u.is_empty());
        let can_edit = self.is_editable;
        let page_for_cover = page.clone();
        let core_for_cover = core.clone();
        let root_for_cover = root.clone();
        let cover = div()
            .id("playlist-cover")
            .flex_none()
            .rounded(px(12.))
            .child(cover_art(
                &self.core.cover,
                &cover_url,
                "",
                200.,
                12.,
                theme.card_bg,
                theme.dim_fg,
            ))
            .context_menu(move |mut menu, _window, _cx| {
                if let Some(url) = copy_cover_url.clone() {
                    let root_c = root_for_cover.clone();
                    menu = menu.item(
                        PopupMenuItem::new("Copy Cover URL")
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                                let _ = root_c.update(cx, |root, cx| root.toast("Cover URL copied", cx));
                            }),
                    );
                }
                if can_edit {
                    let page = page_for_cover.clone();
                    let core = core_for_cover.clone();
                    let root = root_for_cover.clone();
                    menu = menu.item(
                        PopupMenuItem::new("Edit Playlist")
                            .icon(IconName::Pencil)
                            .on_click(move |_, window, cx| {
                                if let Some(page) = page.upgrade() {
                                    playlist_dialogs::open_edit_playlist(
                                        core.clone(),
                                        root.clone(),
                                        page,
                                        window,
                                        cx,
                                    );
                                }
                            }),
                    );
                }
                menu
            });

        let display_title = if self.title.is_empty() {
            if self.loading {
                "Loading...".to_owned()
            } else {
                "Playlist".to_owned()
            }
        } else {
            self.title.clone()
        };
        let mut details = div()
            .v_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .pt(px(2.))
            .child(
                div()
                    .text_size(px(32.))
                    .font_weight(FontWeight::BOLD)
                    .line_height(px(38.))
                    .text_color(theme.fg)
                    .line_clamp(3)
                    .child(display_title),
            );

        let description_text = self.description.trim();
        if !description_text.is_empty() {
            let long = self.description.chars().count() > 200;
            let shown = if self.description_expanded || !long {
                self.description.clone()
            } else {
                truncate_description(&self.description)
            };
            let mut desc_box = div().v_flex().gap_1().child(
                div()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .text_color(theme.dim_fg)
                    .child(shown),
            );
            if long {
                let label = if self.description_expanded { "Show less" } else { "Read more" };
                desc_box = desc_box.child(
                    div()
                        .id("playlist-read-more")
                        .flex_none()
                        .text_size(px(13.))
                        .text_color(theme.accent_text)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.description_expanded = !this.description_expanded;
                            cx.notify();
                        }))
                        .child(label),
                );
            }
            details = details.child(desc_box);
        }

        let year = self.year.clone().filter(|y| !y.is_empty());
        let mut meta = div()
            .h_flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .text_size(px(13.))
            .text_color(theme.dim_fg);
        let mut has_meta = false;
        if !self.kind_label.is_empty() {
            meta = meta.child(div().child(self.kind_label.clone()));
            has_meta = true;
        }
        if let Some(year) = year {
            if has_meta {
                meta = meta.child(div().child(" • "));
            }
            meta = meta.child(div().child(year));
            has_meta = true;
        }
        if !self.author.is_empty() || !self.author_text.is_empty() {
            if has_meta {
                meta = meta.child(div().child(" • "));
            }
            meta = meta.child(self.person_links(&self.author, &self.author_text, theme, "header-artist", 13.));
        }
        details = details.child(meta);
        if !self.stats.is_empty() {
            details = details.child(
                div()
                    .text_size(px(13.))
                    .text_color(theme.dim_fg)
                    .child(self.stats.clone()),
            );
        }

        let mut actions = div().h_flex().items_center().gap_2().pt(px(8.));
        actions = actions.child(pill_button(
            "playlist-play",
            "Play",
            Some(IconName::Play),
            theme,
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.play_all(false, cx);
                cx.notify();
            }),
        ));
        actions = actions.child(secondary_pill(
            "playlist-shuffle",
            Some("Shuffle"),
            Some(IconName::Shuffle),
            theme,
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.play_all(true, cx);
                cx.notify();
            }),
        ));
        if self.can_save() && !self.is_owned && !self.is_local && !self.is_virtual() {
            let star = if self.is_saved { IconName::StarFill } else { IconName::Star };
            let color = if self.is_saved { theme.accent_text } else { theme.fg };
            actions = actions.child(
                Button::new("playlist-save")
                    .secondary()
                    .rounded_full()
                    .icon(icon(star, 18., color))
                    .tooltip(if self.is_saved { "Remove from Library" } else { "Add to Library" })
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.toggle_saved(cx);
                    })),
            );
        }
        let more_builder = self.more_menu(page, core, root);
        actions = actions.child(
            Button::new("playlist-more")
                .ghost()
                .rounded_full()
                .icon(icon(IconName::Ellipsis, 20., theme.fg))
                .tooltip("More Options")
                .dropdown_menu(more_builder),
        );
        details = details.child(actions);

        div()
            .h_flex()
            .w_full()
            .items_start()
            .gap_6()
            .pt(px(24.))
            .pb(px(12.))
            .child(cover)
            .child(details)
    }

    fn render_sort_row(&self, theme: &AppTheme, cx: &mut Context<Self>) -> Div {
        if self.model.fetched.is_empty() || self.is_album {
            return div();
        }
        let page = cx.weak_entity();
        let current_sort = self.model.sort;
        let sort_label = current_sort.label().to_owned();
        let sort_button = Button::new("playlist-sort")
            .secondary()
            .rounded_full()
            .label(sort_label)
            .icon(icon(IconName::ChevronDown, 14., theme.fg))
            .dropdown_menu(move |mut menu, _window, _cx| {
                for kind in SortKind::ALL {
                    let page = page.clone();
                    menu = menu.item(
                        PopupMenuItem::new(kind.label())
                            .checked(kind == current_sort)
                            .on_click(move |_, _, cx| {
                                if let Some(page) = page.upgrade() {
                                    let _ = page.update(cx, |this, cx| this.set_sort(kind, cx));
                                }
                            }),
                    );
                }
                menu
            });
        let visual_descending = if matches!(self.model.sort, SortKind::Views | SortKind::Added) {
            !self.model.descending
        } else {
            self.model.descending
        };
        let dir_icon = if visual_descending { IconName::ArrowDown } else { IconName::ArrowUp };
        let dir_button = icon_button(
            "playlist-sort-dir",
            dir_icon,
            16.,
            theme.fg,
            Some("Toggle sort direction"),
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.model.descending = !this.model.descending;
                this.render_limit = INITIAL_RENDER_LIMIT;
                cx.notify();
            }),
        );
        let select_icon = if self.multi_select { IconName::X } else { IconName::ListChecks };
        let select_color = if self.multi_select { theme.accent_text } else { theme.fg };
        let select_button = icon_button(
            "playlist-select-toggle",
            select_icon,
            18.,
            select_color,
            Some("Select multiple songs"),
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.toggle_multi_select();
                cx.notify();
            }),
        );
        div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .mt_3()
            .mb_1()
            .child(sort_button)
            .child(dir_button)
            .child(div().flex_1())
            .when(self.loading || self.metric_loading, |row| row.child(spinner(theme)))
            .child(select_button)
    }

    fn render_selection_bar(&self, theme: &AppTheme, cx: &mut Context<Self>) -> Div {
        let count = self.model.selected_count();
        let mut bar = div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .px(px(12.))
            .py(px(8.))
            .mb_1()
            .rounded(px(ROW_RADIUS))
            .bg(theme.card_bg)
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .text_color(theme.dim_fg)
                    .child(format!("{count} selected")),
            );
        bar = bar.child(icon_button(
            "playlist-sel-play",
            IconName::Play,
            18.,
            if count > 0 { theme.fg } else { theme.dim_fg },
            Some("Play selected"),
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.play_selected(cx);
                cx.notify();
            }),
        ));
        bar = bar.child(icon_button(
            "playlist-sel-add",
            IconName::ListPlus,
            18.,
            theme.fg,
            Some("Add selected to playlist"),
            cx.listener(|this, _: &ClickEvent, window, cx| {
                let tracks = this.model.selected_tracks();
                if !tracks.is_empty() {
                    playlist_dialogs::open_add_to_playlist(
                        this.core.clone(),
                        this.root.clone(),
                        tracks,
                        window,
                        cx,
                    );
                }
            }),
        ));
        if self.is_owned {
            bar = bar.child(icon_button(
                "playlist-sel-remove",
                IconName::Trash,
                18.,
                theme.danger,
                Some("Remove selected from playlist"),
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.remove_selected(cx);
                    cx.notify();
                }),
            ));
        }
        bar = bar.child(
            Button::new("playlist-sel-all")
                .ghost()
                .label("Select All")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.select_all_visible();
                    cx.notify();
                })),
        );
        bar = bar.child(
            Button::new("playlist-sel-clear")
                .ghost()
                .label("Clear")
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.model.clear_selection();
                    cx.notify();
                })),
        );
        bar = bar.child(icon_button(
            "playlist-sel-cancel",
            IconName::X,
            18.,
            theme.fg,
            Some("Cancel selection"),
            cx.listener(|this, _: &ClickEvent, _, cx| {
                this.cancel_multi_select();
                cx.notify();
            }),
        ));
        bar
    }

    fn render_row(&self, ix: usize, track: &Track, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        let video_id = track.video_id.0.clone();
        let playing = self.core.player.state().is_playing_id(&video_id);
        let selected = self.model.is_selected(&video_id);
        let multi = self.multi_select;
        let downloaded = self.core.downloads.is_downloaded(&video_id);
        let queued = self.core.downloads.is_queued(&video_id);
        let hover_bg = theme.hover;
        let play_bg = theme.playing_bg;
        let selected_bg = theme.selected;
        let title_color = if playing { theme.playing_fg } else { theme.fg };

        let mut row = div()
            .id(("song-row", ix))
            .w_full()
            .h_flex()
            .items_center()
            .gap_3()
            .px(px(10.))
            .py(px(6.))
            .rounded(px(ROW_RADIUS))
            .cursor_pointer()
            .when(playing, |row| row.bg(play_bg))
            .when(!playing && selected, |row| row.bg(selected_bg))
            .hover(move |style| style.bg(hover_bg));

        if multi {
            let check_bg = if selected { theme.accent } else { theme.card_bg };
            let check_border = if selected { theme.accent } else { theme.dim_fg.opacity(0.6) };
            let check_video_id = video_id.clone();
            let check = div()
                .id(("song-check", ix))
                .flex_none()
                .size(px(20.))
                .rounded(px(4.))
                .border_1()
                .border_color(check_border)
                .bg(check_bg)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .when(selected, |box_el| {
                    box_el.child(icon(IconName::Check, 14., theme.accent_fg))
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.toggle_selection(&check_video_id);
                    cx.notify();
                }));
            row = row.child(check);
        }

        let thumb_url = track
            .thumb
            .clone()
            .or_else(|| self.thumb.clone())
            .unwrap_or_default();
        row = row.child(cover_art(
            &self.core.cover,
            &thumb_url,
            &track.video_id.0,
            44.,
            6.,
            theme.card_bg,
            theme.dim_fg,
        ));

        let mut title_line = div()
            .h_flex()
            .items_center()
            .gap_1()
            .min_w_0()
            .child(
                div()
                    .truncate()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(title_color)
                    .child(if track.title.is_empty() {
                        "Unknown title".to_owned()
                    } else {
                        track.title.clone()
                    }),
            );
        if track.is_explicit {
            title_line = title_line.child(explicit_badge(theme));
        }
        if downloaded {
            title_line = title_line.child(
                div()
                    .flex_none()
                    .when(!track.is_explicit, |d| d.ml(px(4.)))
                    .child(icon(IconName::FolderDown, 14., theme.accent_text)),
            );
        } else if queued {
            title_line = title_line.child(
                div()
                    .flex_none()
                    .when(!track.is_explicit, |d| d.ml(px(4.)))
                    .child(icon(IconName::LoaderCircle, 14., theme.dim_fg)),
            );
        }
        let subtitle = self.artist_line(track, theme, &format!("row-{ix}-artist"));
        let titles = div()
            .v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(title_line)
            .child(subtitle);
        row = row.child(titles);

        if !multi {
            let duration = format_track_time(track.duration_seconds);
            if !duration.is_empty() {
                row = row.child(
                    div()
                        .flex_none()
                        .w(px(44.))
                        .text_right()
                        .text_size(px(12.))
                        .text_color(theme.dim_fg)
                        .child(duration),
                );
            }
            if !video_id.is_empty() {
                let like_track = track.clone();
                let status = track.like_status;
                let tooltip = if status == LikeStatus::Like { "Unlike" } else { "Like" };
                row = row.child(icon_button(
                    ("song-like", ix),
                    like_icon(status),
                    16.,
                    like_color(status, theme),
                    Some(tooltip),
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        let next = if like_track.like_status == LikeStatus::Like {
                            LikeStatus::Indifferent
                        } else {
                            LikeStatus::Like
                        };
                        this.set_like(&like_track, next);
                        cx.notify();
                    }),
                ));
            }
            let more_track = track.clone();
            let row_index = ix;
            let more_menu = self.song_menu(&more_track, cx);
            let more = Button::new(("song-more", ix))
                .ghost()
                .rounded_full()
                .icon(icon(IconName::EllipsisVertical, 16., theme.dim_fg))
                .tooltip("More Options")
                .dropdown_menu(more_menu);
            row = row.child(more);
            let click_track = track.clone();
            row = row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.play_displayed_at(row_index, &click_track, cx);
                cx.notify();
            }));
        } else {
            let click_track = track.clone();
            row = row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.toggle_selection(&click_track.video_id.0);
                cx.notify();
            }));
        }

        let menu_track = track.clone();
        row.context_menu(self.song_menu(&menu_track, cx)).into_any_element()
    }

    fn render_empty_or_loading(&self, theme: &AppTheme) -> Div {
        if self.loading {
            div()
                .w_full()
                .py(px(48.))
                .flex()
                .items_center()
                .justify_center()
                .child(spinner(theme))
        } else {
            div()
                .w_full()
                .py(px(36.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(14.))
                .text_color(theme.dim_fg)
                .child(self.empty_message.clone())
        }
    }
}

impl Render for PlaylistPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme_for(cx);
        let header = self.render_header(&theme, cx);
        let sort_row = self.render_sort_row(&theme, cx);
        let selection_bar = if self.multi_select {
            Some(self.render_selection_bar(&theme, cx))
        } else {
            None
        };
        let displayed = self.model.displayed();
        let total = displayed.len();
        let limit = self.render_limit.max(RENDER_CHUNK);
        let rows: Vec<AnyElement> = if total == 0 {
            vec![self.render_empty_or_loading(&theme).into_any_element()]
        } else {
            displayed
                .iter()
                .take(limit)
                .enumerate()
                .map(|(ix, track)| self.render_row(ix, track, &theme, cx))
                .collect()
        };
        let remaining = total.saturating_sub(limit);
        let load_more = if remaining > 0 {
            Some(
                div()
                    .w_full()
                    .py(px(16.))
                    .flex()
                    .justify_center()
                    .child(
                        Button::new("playlist-load-more")
                            .secondary()
                            .rounded_full()
                            .label(format!("Load more ({remaining} remaining)"))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.render_limit += RENDER_CHUNK;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        div()
            .v_flex()
            .size_full()
            .bg(theme.view_bg)
            .text_color(theme.fg)
            .child(
                div()
                    .id("playlist-scroll")
                    .overflow_y_scroll()
                    .size_full()
                    .child(
                        div()
                            .v_flex()
                            .w_full()
                            .max_w(px(1024.))
                            .mx_auto()
                            .px(px(24.))
                            .pb(px(48.))
                            .child(header)
                            .child(sort_row)
                            .when_some(selection_bar, |content, bar| content.child(bar))
                            .children(rows)
                            .when_some(load_more, |content, more| content.child(more)),
                    ),
            )
    }
}

// -- fetch helpers --------------------------------------------------------

async fn fetch_details(
    api: &dyn crate::net::browse::Browse,
    http: &reqwest::Client,
    auth: Option<HttpAuth>,
    id: String,
) -> Result<Fetched, NetError> {
    let mut playlist_id = id;
    if playlist_id.starts_with("OLAK") {
        if let Ok(Some(new_id)) = playlists::get_album_browse_id(http, auth.as_ref(), &playlist_id).await {
            if new_id.starts_with("MPRE") {
                tracing::info!(from = %playlist_id, to = %new_id, "converted album id");
                playlist_id = new_id;
            }
        }
        if playlist_id.starts_with("OLAK") {
            let (title, items) = playlists::raw_parse_playlist(api, &format!("VL{playlist_id}")).await?;
            let tracks: Vec<Track> = items.iter().filter_map(|item| item.to_track()).collect();
            if !tracks.is_empty() {
                return Ok(Fetched::Raw { title, tracks });
            }
        }
    }
    if playlist_id.starts_with("FEmusic_library_privately_owned") {
        let mut album = playlists::get_upload_album(api, &playlist_id).await?;
        let all_songs = playlists::get_upload_songs(api).await.unwrap_or_default();
        let by_id: HashMap<String, Track> = all_songs
            .into_iter()
            .map(|song| (song.video_id.0.clone(), song))
            .collect();
        let album_thumb = album.thumbnails.last().cloned();
        let album_artists = album.author.clone();
        let album_title = album.title.clone();
        for track in &mut album.tracks {
            let reference = by_id.get(track.video_id.as_str());
            if track.thumb.is_none() {
                track.thumb = reference
                    .and_then(|r| r.thumb.clone())
                    .or_else(|| album_thumb.clone());
            }
            if let Some(reference) = reference.filter(|r| !r.artists.is_empty()) {
                track.artists = reference.artists.clone();
            } else if track.artists.is_empty() && !album_artists.is_empty() {
                track.artists = album_artists.clone();
            }
            if !track.artists.is_empty() {
                track.artist = track
                    .artists
                    .iter()
                    .map(|a| a.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
            } else if let Some(reference) = reference {
                track.artist = reference.artist.clone();
            }
            if track.album.is_none() {
                track.album = Some(Named {
                    name: album_title.clone(),
                    id: Some(playlist_id.clone()),
                });
            }
        }
        return Ok(Fetched::Details(Box::new(album)));
    }
    if playlist_id == "LM" {
        let details = playlists::get_playlist(api, "LM", None).await?;
        return Ok(Fetched::Details(Box::new(details)));
    }
    if playlist_id.starts_with("MPRE") {
        let details = playlists::get_album(api, &playlist_id).await?;
        return Ok(Fetched::Details(Box::new(details)));
    }
    if playlists::is_podcast(&playlist_id) {
        let details = playlists::get_podcast(api, &playlist_id, None).await?;
        return Ok(Fetched::Details(Box::new(details)));
    }
    let mut last_err = None;
    for attempt in 0..3 {
        match playlists::get_playlist(api, &playlist_id, None).await {
            Ok(details) if !details.title.is_empty() => {
                return Ok(Fetched::Details(Box::new(details)));
            }
            Err(err) if attempt == 0 && playlist_id.starts_with("PL") => {
                match playlists::get_podcast(api, &format!("MPSP{playlist_id}"), None).await {
                    Ok(details) => return Ok(Fetched::Details(Box::new(details))),
                    Err(_) => {
                        tracing::warn!(%err, attempt = attempt + 1, "playlist fetch attempt failed");
                        last_err = Some(err);
                    }
                }
            }
            Ok(details) => {
                if attempt == 2 {
                    return Ok(Fetched::Details(Box::new(details)));
                }
            }
            Err(err) => {
                tracing::warn!(%err, attempt = attempt + 1, "playlist fetch attempt failed");
                last_err = Some(err);
            }
        }
        if attempt < 2 {
            tokio::time::sleep(Duration::from_millis(1500)).await;
        }
    }
    Err(last_err.unwrap_or_else(|| NetError::Message("Failed to fetch playlist after retries".to_owned())))
}

// -- pure display helpers -------------------------------------------------

fn is_album_id(id: &str) -> bool {
    id.starts_with("MPRE") || id.starts_with("OLAK")
}

fn is_inf_id(id: &str) -> bool {
    id.starts_with("RD") || id.starts_with("VLRD")
}

fn is_virtual_id(id: &str) -> bool {
    id == "DOWNLOADS"
        || id == "UPLOADS"
        || id == "HISTORY"
        || id.starts_with("UPLOAD")
        || id.starts_with("UPLOAD_ARTIST::")
}

fn shown_list_title(playlist_id: &str, cached: &str) -> String {
    match playlist_id {
        "LM" => crate::i18n::gettext(playlists::LIKED_TITLE),
        id if id.len() == 2 => crate::i18n::gettext(cached),
        _ => cached.to_owned(),
    }
}

fn shown_list_description(playlist_id: &str, cached: &str) -> String {
    if playlist_id == "LM" {
        crate::i18n::gettext(playlists::LIKED_DESCRIPTION)
    } else {
        cached.to_owned()
    }
}

fn privacy_label(text: &str) -> String {
    match text.to_uppercase().as_str() {
        "PUBLIC" => "Public".to_owned(),
        "PRIVATE" => "Private".to_owned(),
        "UNLISTED" => "Unlisted".to_owned(),
        _ => capitalize_first(text),
    }
}

fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + &chars.as_str().to_lowercase(),
        None => String::new(),
    }
}

fn count_text(n: usize, podcast: bool) -> String {
    if podcast {
        if n == 1 {
            "1 episode".to_owned()
        } else {
            format!("{n} episodes")
        }
    } else if n == 1 {
        "1 song".to_owned()
    } else {
        format!("{n} songs")
    }
}

fn long_duration(total: u32) -> String {
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours} hr {minutes} min")
    } else {
        format!("{minutes} min {seconds} sec")
    }
}

fn short_duration(total: u32) -> String {
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    if hours > 0 {
        format!("{hours} hr {minutes} min")
    } else {
        format!("{minutes} min")
    }
}

fn stats_line(n: usize, total: u32, podcast: bool) -> String {
    let mut parts = vec![count_text(n, podcast)];
    if total > 0 {
        parts.push(long_duration(total));
    }
    parts.join(" • ")
}

fn download_stats(n: usize, total: u32) -> String {
    let mut parts = vec![if n == 1 {
        "1 song available offline".to_owned()
    } else {
        format!("{n} songs available offline")
    }];
    if total > 0 {
        parts.push(short_duration(total));
    }
    parts.join(" • ")
}

fn upload_stats(n: usize, total: u32) -> String {
    let mut parts = vec![if n == 1 {
        "1 uploaded song".to_owned()
    } else {
        format!("{n} uploaded songs")
    }];
    if total > 0 {
        parts.push(short_duration(total));
    }
    parts.join(" • ")
}

fn tracks_next_toast(n: usize) -> String {
    format!("Playing {n} track{} next", if n == 1 { "" } else { "s" })
}

fn added_to_queue_toast(n: usize) -> String {
    format!("Added {n} track{} to queue", if n == 1 { "" } else { "s" })
}

fn truncate_description(text: &str) -> String {
    let head: String = text.chars().take(200).collect();
    match head.rfind(' ') {
        Some(i) => format!("{}...", &head[..i]),
        None => format!("{head}..."),
    }
}

fn yt_music_link(item_id: &str, is_album: bool, audio_playlist_id: Option<&str>) -> String {
    if item_id.is_empty() {
        return String::new();
    }
    if item_id.starts_with("OLAK") {
        return format!("https://music.youtube.com/playlist?list={item_id}");
    }
    if item_id.starts_with("MPSP") {
        return format!("https://music.youtube.com/browse/{item_id}");
    }
    if is_album || item_id.starts_with("MPRE") {
        return match audio_playlist_id {
            Some(pid) => format!("https://music.youtube.com/playlist?list={pid}"),
            None => format!("https://music.youtube.com/browse/{item_id}"),
        };
    }
    format!("https://music.youtube.com/playlist?list={item_id}")
}
