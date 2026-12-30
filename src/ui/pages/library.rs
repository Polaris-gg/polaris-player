//! Library and Uploads pages for GPUI.
//!
//! Signed in, the page reads the account's playlists, albums and artists from
//! `library_cache.json` first and refreshes them from `net::library`. Signed
//! out, the same sections show what lives on this device: Downloads, likes,
//! local playlists, saved YouTube cards and local artist subscriptions.
//!
//! Sections share one filter and one persisted sort order. Cards carry the
//! collection menu (queue, radio, downloads, delete/remove) and the page greys
//! out cards that cannot be played while offline.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tab::{Tab as ComponentTab, TabBar};
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::CoreRef;
use crate::model::{ItemKind, LikeStatus, MediaItem, Track};
use crate::net::browse::Browse;
use crate::net::ytmusic::AuthState;
use crate::queue::QueueSource;
use crate::state::PlayerEvent;
use crate::ui::components::{
    explicit_badge, icon, icon_button, secondary_pill, section_title, spinner, status_block, CARD_RADIUS, ROW_RADIUS,
};
use crate::ui::cover::cover_art;
use crate::ui::root::AppRoot;
use crate::ui::theme::{theme_for, AppTheme};

pub(crate) const DOWNLOADS_ID: &str = "DL";
const SORT_PREF: &str = "library_sort";
const VIEW_PREF: &str = "library_view_mode";
const SORT_RECENT: u32 = 0;
const SORT_LABELS: [&str; 4] = [tr_noop!("Recent"), tr_noop!("Oldest"), tr_noop!("Name (A-Z)"), tr_noop!("Name (Z-A)")];
const LIBRARY_LABELS: [&str; 5] = ["playlists", "albums", "artists", "upload albums", "upload artists"];
const PINNED: [&str; 5] = ["LM", "SS", "SE", DOWNLOADS_ID, crate::local_library::LIKED_ID];

#[derive(Clone, Copy, PartialEq, Eq)]
enum LibraryTab {
    Library,
    Uploads,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Grid,
    List,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CollectionMode {
    Play,
    Next,
    Queue,
}

type SavedLibrary = HashMap<String, Vec<MediaItem>>;

pub struct LibraryPage {
    core: CoreRef,
    root: Entity<AppRoot>,
    tab: LibraryTab,
    sort: u32,
    view_mode: ViewMode,
    query: String,
    playlists: Vec<MediaItem>,
    albums: Vec<MediaItem>,
    artists: Vec<MediaItem>,
    upload_albums: Vec<MediaItem>,
    upload_artists: Vec<MediaItem>,
    loading: bool,
    error: Option<String>,
    offline_cached: HashSet<String>,
    last_auth: AuthState,
    _subscriptions: Vec<Subscription>,
}

impl LibraryPage {
    pub fn new(core: CoreRef, root: Entity<AppRoot>, cx: &mut Context<Self>) -> Self {
        let prefs = core.paths.read_prefs();
        let sort = prefs
            .get(SORT_PREF)
            .and_then(|v| v.as_u64())
            .map(|v| v as u32)
            .unwrap_or(SORT_RECENT)
            .min(SORT_LABELS.len() as u32 - 1);
        let view_mode = match prefs.get(VIEW_PREF).and_then(|v| v.as_str()) {
            Some("list") => ViewMode::List,
            _ => ViewMode::Grid,
        };
        let auth = core.net.client().auth_state();
        let hub = core.hub.clone();
        let watch_core = core.clone();

        let mut page = Self {
            core,
            root,
            tab: LibraryTab::Library,
            sort,
            view_mode,
            query: String::new(),
            playlists: Vec::new(),
            albums: Vec::new(),
            artists: Vec::new(),
            upload_albums: Vec::new(),
            upload_artists: Vec::new(),
            loading: false,
            error: None,
            offline_cached: HashSet::new(),
            last_auth: auth,
            _subscriptions: Vec::new(),
        };
        page.load_from_disk_or_local();

        let sub = cx.subscribe(&hub, |this, _hub, event: &PlayerEvent, cx| {
            if matches!(event, PlayerEvent::Auth) {
                let state = this.core.net.client().auth_state();
                this.on_auth_changed(state, cx);
                cx.notify();
            }
        });
        page._subscriptions.push(sub);

        cx.spawn(async move |this, cx| {
            let mut auth = watch_core.net.client().subscribe_auth();
            loop {
                if auth.changed().await.is_err() {
                    break;
                }
                let state = auth.borrow_and_update().clone();
                let updated = this.update(cx, |this, cx| {
                    this.on_auth_changed(state, cx);
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();

        if page.signed_in() && page.core.online.is_online() {
            page.fetch_remote(cx);
        }
        page.apply_offline_state(cx);
        page
    }

    pub fn set_filter(&mut self, text: &str, cx: &mut Context<Self>) {
        self.query = text.trim().to_lowercase();
        cx.notify();
    }

    /// Reload from the on-disk cache (or the local library) and fetch again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.signed_in() && self.loading {
            return;
        }
        self.error = None;
        self.load_from_disk_or_local();
        if self.signed_in() && self.core.online.is_online() {
            self.fetch_remote(cx);
        }
        self.apply_offline_state(cx);
        cx.notify();
    }

    /// Grey out cards that cannot be opened while offline.
    pub fn apply_offline_state(&mut self, cx: &mut Context<Self>) {
        if self.core.online.is_online() {
            self.offline_cached.clear();
            cx.notify();
            return;
        }
        let mut ids: Vec<String> = Vec::new();
        for item in self.playlists.iter().chain(self.albums.iter()).chain(self.upload_albums.iter()) {
            if item.id != DOWNLOADS_ID && !item.id.is_empty() && !crate::local_library::is_local(&item.id) {
                ids.push(item.id.clone());
            }
        }
        if ids.is_empty() {
            self.offline_cached.clear();
            cx.notify();
            return;
        }
        let caches = self.core.net.caches().clone();
        let handle = self.core.net.spawn(async move {
            tokio::task::spawn_blocking(move || {
                let mut cached = HashSet::new();
                for id in ids {
                    if caches.disk().has_tracks(&id) {
                        cached.insert(id);
                    }
                }
                cached
            })
            .await
            .unwrap_or_default()
        });
        cx.spawn(async move |this, cx| {
            let cached = handle.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                if !this.core.online.is_online() {
                    this.offline_cached = cached;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Forget the cached picture of one playlist card so it reloads.
    pub fn invalidate_card(&mut self, playlist_id: &str, cx: &mut Context<Self>) {
        if let Some(item) = self.playlists.iter().find(|item| item.id == playlist_id) {
            if let Some(url) = item.thumb.as_deref().filter(|url| !url.is_empty()) {
                self.core.cover.forget(url);
            }
        }
        cx.notify();
    }

    fn signed_in(&self) -> bool {
        matches!(self.core.net.client().auth_state(), AuthState::Authenticated(_))
    }

    fn signed_out(&self) -> bool {
        matches!(self.core.net.client().auth_state(), AuthState::Anonymous | AuthState::Invalid(_))
    }

    fn on_auth_changed(&mut self, state: AuthState, cx: &mut Context<Self>) {
        if self.last_auth == state {
            return;
        }
        self.last_auth = state.clone();
        match state {
            AuthState::Authenticated(_) => {
                if self.playlists.is_empty() {
                    self.load_from_disk_or_local();
                }
                if self.core.online.is_online() {
                    self.fetch_remote(cx);
                }
                self.apply_offline_state(cx);
            }
            AuthState::Anonymous | AuthState::Invalid(_) => {
                forget_library(&self.core.paths);
                self.loading = false;
                self.error = None;
                self.offline_cached.clear();
                self.playlists.clear();
                self.albums.clear();
                self.artists.clear();
                self.upload_albums.clear();
                self.upload_artists.clear();
                self.load_from_disk_or_local();
                self.apply_offline_state(cx);
            }
            AuthState::Unverified => {
                if self.playlists.is_empty() {
                    self.load_from_disk_or_local();
                }
                self.apply_offline_state(cx);
            }
        }
    }

    fn load_from_disk_or_local(&mut self) {
        if self.signed_out() {
            forget_library(&self.core.paths);
            self.playlists = with_local_items(&self.core, Vec::new());
            self.albums = saved_albums(&self.core);
            self.artists = self.core.local.subscriptions();
            self.upload_albums.clear();
            self.upload_artists.clear();
            return;
        }
        let mut saved = read_library(&self.core.paths);
        if saved.is_empty() {
            self.playlists = with_local_items(&self.core, Vec::new());
            return;
        }
        let empty = Vec::new();
        if self.core.net.caches().library_ids().is_none() {
            let playlists = saved.get("playlists").unwrap_or(&empty);
            let albums = saved.get("albums").unwrap_or(&empty);
            self.core
                .net
                .caches()
                .set_library_ids(crate::net::playlists::library_ids_of(playlists, albums));
        }
        self.playlists = with_local_items(&self.core, saved.remove("playlists").unwrap_or_default());
        self.albums = saved.remove("albums").unwrap_or_default();
        self.artists = saved.remove("artists").unwrap_or_default();
        self.upload_albums = saved.remove("upload albums").unwrap_or_default();
        self.upload_artists = saved.remove("upload artists").unwrap_or_default();
    }

    fn fetch_remote(&mut self, cx: &mut Context<Self>) {
        if self.loading || !self.signed_in() || !self.core.online.is_online() {
            return;
        }
        self.loading = true;
        self.error = None;
        let api: Arc<dyn Browse> = self.core.net.client().api();
        let net = self.core.net.clone();
        let playlists = net.spawn(crate::net::library::library_playlists(api.clone()));
        let albums = net.spawn(crate::net::library::library_albums(api.clone()));
        let artists = net.spawn(crate::net::library::library_subscriptions(api.clone()));
        let upload_albums = net.spawn(crate::net::library::upload_albums(api.clone()));
        let upload_artists = net.spawn(crate::net::library::upload_artists(api));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let results = [playlists.await, albums.await, artists.await, upload_albums.await, upload_artists.await];
            let _ = this.update(cx, |this, cx| {
                this.apply_fetch_results(results, cx);
            });
        })
        .detach();
    }

    fn apply_fetch_results(
        &mut self,
        results: [Result<Result<Vec<MediaItem>, crate::net::ytmusic::NetError>, tokio::task::JoinError>; 5],
        cx: &mut Context<Self>,
    ) {
        if self.signed_out() {
            self.loading = false;
            cx.notify();
            return;
        }
        let mut saved = read_library(&self.core.paths);
        let mut fresh_playlists: Option<Vec<MediaItem>> = None;
        let mut fresh_albums: Option<Vec<MediaItem>> = None;
        let mut any_ok = false;
        for (index, result) in results.into_iter().enumerate() {
            let label = LIBRARY_LABELS[index];
            match result {
                Ok(Ok(items)) => {
                    any_ok = true;
                    saved.insert(label.to_owned(), items.clone());
                    match index {
                        0 => {
                            fresh_playlists = Some(items.clone());
                            self.playlists = with_local_items(&self.core, items);
                        }
                        1 => {
                            fresh_albums = Some(items.clone());
                            self.albums = items;
                        }
                        2 => {
                            self.core.net.caches().add_subscriptions(items.iter().map(|item| item.id.clone()));
                            self.artists = items;
                        }
                        3 => self.upload_albums = items,
                        4 => self.upload_artists = items,
                        _ => {}
                    }
                }
                Ok(Err(err)) => {
                    tracing::warn!(%err, label, "library fetch failed");
                }
                Err(err) => {
                    tracing::warn!(%err, label, "library fetch task failed");
                }
            }
        }
        if let (Some(playlists), Some(albums)) = (&fresh_playlists, &fresh_albums) {
            let caches = self.core.net.caches();
            caches.set_library_ids(crate::net::playlists::library_ids_of(playlists, albums));
            caches.set_library_playlists(playlists.clone());
        }
        write_library(&self.core.paths, saved);
        self.loading = false;
        if !any_ok {
            self.error = Some(tr!("Couldn't refresh your library. Check your connection."));
        } else {
            self.error = None;
        }
        self.apply_offline_state(cx);
        cx.notify();
    }

    fn refresh_local(&mut self, cx: &mut Context<Self>) {
        if self.signed_out() {
            self.load_from_disk_or_local();
        } else {
            let signed_in = self.core.net.client().is_authenticated();
            let remote: Vec<MediaItem> = self
                .playlists
                .iter()
                .filter(|item| {
                    item.id != DOWNLOADS_ID
                        && !crate::local_library::is_local(&item.id)
                        && (signed_in || !self.core.local.is_saved(&item.id))
                })
                .cloned()
                .collect();
            self.playlists = with_local_items(&self.core, remote);
            if !signed_in {
                self.albums = saved_albums(&self.core);
                self.artists = self.core.local.subscriptions();
            }
        }
        self.apply_offline_state(cx);
        cx.notify();
    }

    fn activate(&mut self, item: &MediaItem, cx: &mut Context<Self>) {
        let root = self.root.clone();
        if item.kind == ItemKind::Playlist && item.id == DOWNLOADS_ID {
            root.update(cx, |root, cx| root.open_downloads(cx));
            return;
        }
        match item.kind {
            ItemKind::Playlist => {
                let (id, title, thumb) = (item.id.clone(), item.title.clone(), item.thumb.clone());
                root.update(cx, |root, cx| root.open_playlist(id, title, thumb, false, cx));
            }
            ItemKind::Album => {
                let (id, title, thumb) = (item.id.clone(), item.title.clone(), item.thumb.clone());
                root.update(cx, |root, cx| root.open_playlist(id, title, thumb, true, cx));
            }
            ItemKind::Artist if is_upload_artist(item) => {
                let (id, title) = (item.id.clone(), item.title.clone());
                root.update(cx, |root, cx| root.open_upload_artist(id, title, cx));
            }
            ItemKind::Artist => {
                let (id, title) = (item.id.clone(), item.title.clone());
                root.update(cx, |root, cx| root.open_artist(Some(id), title, cx));
            }
            _ => {}
        }
    }

    fn set_sort(&mut self, sort: u32, cx: &mut Context<Self>) {
        self.sort = sort.min(SORT_LABELS.len() as u32 - 1);
        let sort = self.sort;
        self.core.paths.update_prefs(|prefs| {
            prefs.insert(SORT_PREF.into(), serde_json::json!(sort));
        });
        cx.notify();
    }

    fn toggle_view(&mut self, cx: &mut Context<Self>) {
        self.view_mode = match self.view_mode {
            ViewMode::Grid => ViewMode::List,
            ViewMode::List => ViewMode::Grid,
        };
        let mode = match self.view_mode {
            ViewMode::Grid => "grid",
            ViewMode::List => "list",
        };
        self.core.paths.update_prefs(|prefs| {
            prefs.insert(VIEW_PREF.into(), serde_json::Value::String(mode.to_owned()));
        });
        cx.notify();
    }

    fn queue_collection(&mut self, tracks: Vec<Track>, source: QueueSource, mode: CollectionMode, cx: &mut Context<Self>) {
        let tracks: Vec<Track> = tracks.into_iter().filter(|track| !track.video_id.0.is_empty() && track.is_available).collect();
        if tracks.is_empty() {
            self.root.update(cx, |root, cx| root.toast(tr!("Nothing to play"), cx));
            return;
        }
        let count = tracks.len();
        match mode {
            CollectionMode::Play => self.core.player.play_tracks(tracks, 0, false, Some(source), false),
            CollectionMode::Next => {
                self.core.player.add_to_queue(tracks, true);
                let root = self.root.clone();
                root.update(cx, |root, cx| {
                    root.toast(trn!("Playing {n} track next", "Playing {n} tracks next", count), cx);
                });
            }
            CollectionMode::Queue => {
                self.core.player.add_to_queue(tracks, false);
                let root = self.root.clone();
                root.update(cx, |root, cx| {
                    root.toast(trn!("Added {n} track to queue", "Added {n} tracks to queue", count), cx);
                });
            }
        }
    }

    fn start_collection(&mut self, item: MediaItem, mode: CollectionMode, cx: &mut Context<Self>) {
        let source = QueueSource::new(item.id.clone(), item.title.clone());
        if is_on_device_item(&item) {
            let tracks = device_tracks(&self.core, &item);
            self.queue_collection(tracks, source, mode, cx);
            return;
        }
        if !self.core.online.is_online() {
            let tracks = self.core.net.caches().disk().get(&item.id).map(|cached| cached.tracks).unwrap_or_default();
            self.queue_collection(tracks, source, mode, cx);
            return;
        }
        let root = self.root.clone();
        root.update(cx, |root, cx| root.toast(tr!("Loading..."), cx));
        let api: Arc<dyn Browse> = self.core.net.client().api();
        let wanted = item.clone();
        let handle = self.core.net.spawn(async move { collection_tracks(&*api, &wanted).await.0 });
        cx.spawn(async move |this, cx| {
            let tracks = handle.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.queue_collection(tracks, source, mode, cx);
            });
        })
        .detach();
    }

    fn start_download_collection(&mut self, item: MediaItem, cx: &mut Context<Self>) {
        if !self.core.online.is_online() {
            self.root.update(cx, |root, cx| root.toast(tr!("Downloads need an internet connection"), cx));
            return;
        }
        if is_on_device_item(&item) {
            let tracks = device_tracks(&self.core, &item);
            if tracks.is_empty() {
                self.root.update(cx, |root, cx| root.toast(tr!("Nothing here is downloaded"), cx));
            } else {
                self.core.downloads.queue_tracks(tracks, &item.title, &item.id);
                self.root.update(cx, |root, cx| root.toast(tr!("Downloading..."), cx));
            }
            return;
        }
        let api: Arc<dyn Browse> = self.core.net.client().api();
        let wanted = item.clone();
        let handle = self.core.net.spawn(async move { collection_tracks(&*api, &wanted).await.0 });
        let title = item.title.clone();
        let id = item.id.clone();
        cx.spawn(async move |this, cx| {
            let tracks = handle.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                if tracks.is_empty() {
                    this.root.update(cx, |root, cx| root.toast(tr!("Nothing to play"), cx));
                } else {
                    this.core.downloads.queue_tracks(tracks, &title, &id);
                    this.root.update(cx, |root, cx| root.toast(tr!("Downloading..."), cx));
                }
            });
        })
        .detach();
    }

    fn start_collection_radio(&mut self, item: MediaItem, cx: &mut Context<Self>) {
        if !self.core.online.is_online() {
            self.root.update(cx, |root, cx| root.toast(tr!("Radio unavailable"), cx));
            return;
        }
        self.root.update(cx, |root, cx| root.toast(tr!("Starting radio..."), cx));
        let known = item
            .playlist_id
            .clone()
            .or_else(|| (!item.id.starts_with("MPRE")).then(|| item.id.trim_start_matches("VL").to_owned()));
        if let Some(playlist_id) = known.filter(|id| !id.is_empty()) {
            self.core.player.start_radio(None, Some(seed_playlist(&playlist_id)), &item.title);
            return;
        }
        let api: Arc<dyn Browse> = self.core.net.client().api();
        let wanted = item.clone();
        let handle = self.core.net.spawn(async move { collection_tracks(&*api, &wanted).await.1 });
        let title = item.title.clone();
        cx.spawn(async move |this, cx| {
            let playlist_id = handle.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| match playlist_id {
                Some(playlist_id) => this.core.player.start_radio(None, Some(seed_playlist(&playlist_id)), &title),
                None => {
                    this.root.update(cx, |root, cx| root.toast(tr!("Radio unavailable"), cx));
                }
            });
        })
        .detach();
    }

    fn start_artist_radio(&mut self, item: MediaItem, cx: &mut Context<Self>) {
        if !self.core.online.is_online() {
            self.root.update(cx, |root, cx| root.toast(tr!("Radio unavailable"), cx));
            return;
        }
        self.root.update(cx, |root, cx| root.toast(tr!("Starting radio..."), cx));
        let api: Arc<dyn Browse> = self.core.net.client().api();
        let channel_id = item.id.clone();
        let handle = self.core.net.spawn(async move { crate::net::artist::get_artist(api, &channel_id).await });
        cx.spawn(async move |this, cx| {
            let outcome = handle.await;
            let _ = this.update(cx, |this, cx| match outcome {
                Ok(Ok(artist)) => {
                    let top_song = artist
                        .songs
                        .as_ref()
                        .and_then(|section| section.results.first())
                        .map(|track| track.video_id.0.clone())
                        .filter(|id| !id.is_empty());
                    match (artist.radio_id, top_song) {
                        (Some(radio), _) => this.core.player.start_radio(None, Some(radio), &artist.name),
                        (None, Some(seed)) => this.core.player.start_radio(Some(seed), None, &artist.name),
                        (None, None) => {
                            this.root.update(cx, |root, cx| root.toast(tr!("Radio unavailable"), cx));
                        }
                    }
                }
                Ok(Err(err)) => {
                    tracing::warn!(%err, "artist radio failed");
                    this.root.update(cx, |root, cx| root.toast(tr!("Radio unavailable"), cx));
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    fn delete_remote_playlist(&mut self, id: String, cx: &mut Context<Self>) {
        let api: Arc<dyn Browse> = self.core.net.client().api();
        let id_async = id.clone();
        let handle = self.core.net.spawn(async move { crate::net::playlists::delete_playlist(&*api, &id_async).await });
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let outcome = handle.await;
            let _ = this.update(cx, |this, cx| match outcome {
                Ok(Ok(())) => {
                    this.playlists.retain(|item| item.id != id);
                    let mut saved = read_library(&this.core.paths);
                    if let Some(list) = saved.get_mut("playlists") {
                        list.retain(|item| item.id != id);
                    }
                    write_library(&this.core.paths, saved);
                    this.core.net.caches().clear_library_ids();
                    this.apply_offline_state(cx);
                    root.update(cx, |root, cx| root.toast(tr!("Playlist deleted"), cx));
                    cx.notify();
                }
                Ok(Err(err)) => {
                    tracing::warn!(%err, "delete playlist failed");
                    root.update(cx, |root, cx| root.toast(tr!("Failed to delete the playlist"), cx));
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    fn remove_remote_playlist(&mut self, item: MediaItem, cx: &mut Context<Self>) {
        let api: Arc<dyn Browse> = self.core.net.client().api();
        let id = item.id.clone();
        let id_async = id.clone();
        let handle = self
            .core
            .net
            .spawn(async move { crate::net::playlists::rate_playlist(&*api, &id_async, LikeStatus::Indifferent).await });
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let outcome = handle.await;
            let _ = this.update(cx, |this, cx| match outcome {
                Ok(Ok(())) => {
                    this.playlists.retain(|entry| entry.id != id);
                    let mut saved = read_library(&this.core.paths);
                    if let Some(list) = saved.get_mut("playlists") {
                        list.retain(|entry| entry.id != id);
                    }
                    write_library(&this.core.paths, saved);
                    this.core.net.caches().clear_library_ids();
                    this.apply_offline_state(cx);
                    root.update(cx, |root, cx| root.toast(tr!("Removed from library"), cx));
                    cx.notify();
                }
                Ok(Err(err)) => {
                    tracing::warn!(%err, "remove from library failed");
                    root.update(cx, |root, cx| root.toast(tr!("Failed to remove"), cx));
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    fn unsubscribe_remote_artist(&mut self, item: MediaItem, cx: &mut Context<Self>) {
        let api: Arc<dyn Browse> = self.core.net.client().api();
        let id = item.id.clone();
        let id_async = id.clone();
        let handle = self.core.net.spawn(async move { crate::net::artist::unsubscribe(&*api, &id_async).await });
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let outcome = handle.await;
            let _ = this.update(cx, |this, cx| match outcome {
                Ok(Ok(())) => {
                    this.core.net.caches().set_subscribed(&id, false);
                    this.artists.retain(|entry| entry.id != id);
                    let mut saved = read_library(&this.core.paths);
                    if let Some(list) = saved.get_mut("artists") {
                        list.retain(|entry| entry.id != id);
                    }
                    write_library(&this.core.paths, saved);
                    this.apply_offline_state(cx);
                    root.update(cx, |root, cx| root.toast(tr!("Unsubscribed"), cx));
                    cx.notify();
                }
                Ok(Err(err)) => {
                    tracing::warn!(%err, "unsubscribe failed");
                    root.update(cx, |root, cx| root.toast(tr!("Failed to remove"), cx));
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    fn delete_upload_entity(&mut self, entity_id: String, cx: &mut Context<Self>) {
        let api: Arc<dyn Browse> = self.core.net.client().api();
        let id_async = entity_id.clone();
        let handle = self.core.net.spawn(async move { crate::net::uploads::delete_entity(&*api, &id_async).await });
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let outcome = handle.await;
            let _ = this.update(cx, |this, cx| match outcome {
                Ok(Ok(())) => {
                    this.upload_albums.retain(|item| item.id != entity_id);
                    let mut saved = read_library(&this.core.paths);
                    if let Some(list) = saved.get_mut("upload albums") {
                        list.retain(|item| item.id != entity_id);
                    }
                    write_library(&this.core.paths, saved);
                    this.apply_offline_state(cx);
                    root.update(cx, |root, cx| root.toast(tr!("Upload deleted"), cx));
                    cx.notify();
                }
                Ok(Err(err)) => {
                    tracing::warn!(%err, "delete upload failed");
                    root.update(cx, |root, cx| root.toast(tr!("Failed to delete the upload"), cx));
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    fn section(
        &self,
        cx: &mut Context<Self>,
        title: String,
        key: &'static str,
        items: Vec<MediaItem>,
        cacheable: bool,
        show_new_playlist: bool,
    ) -> AnyElement {
        let theme = theme_for(cx);
        let page = cx.entity();
        let online = self.core.online.is_online();
        let mut header = div()
            .h_flex()
            .items_center()
            .justify_between()
            .w_full()
            .child(section_title(title, &theme));
        if show_new_playlist {
            let core_cb = self.core.clone();
            let root_cb = self.root.clone();
            header = header.child(
                secondary_pill(
                    "library-new-playlist",
                    Some(tr!("New Playlist")),
                    Some(IconName::Plus),
                    &theme,
                    move |_, window, cx| {
                        crate::ui::playlist_dialogs::open_create_playlist(core_cb.clone(), root_cb.clone(), window, cx);
                    },
                )
                .small(),
            );
        }
        let current_id = self.core.player.state().video_id();
        let queue_source = self.core.player.queue_source_id();
        let body: AnyElement = if self.view_mode == ViewMode::Grid {
            let cards: Vec<AnyElement> = items
                .iter()
                .map(|item| {
                    let playing = item.id.as_str() == current_id.as_str()
                        || queue_source.as_deref() == Some(item.id.as_str());
                    let available = online
                        || item.id == DOWNLOADS_ID
                        || crate::local_library::is_local(&item.id)
                        || (cacheable && self.offline_cached.contains(&item.id));
                    let downloaded = item_is_downloaded(&self.core, item);
                    render_item_card(
                        page.clone(),
                        self.core.clone(),
                        self.root.clone(),
                        &theme,
                        item.clone(),
                        key,
                        available,
                        playing,
                        downloaded,
                    )
                })
                .collect();
            div().flex().flex_row().flex_wrap().gap_4().w_full().children(cards).into_any_element()
        } else {
            let rows: Vec<AnyElement> = items
                .iter()
                .map(|item| {
                    let playing = item.id.as_str() == current_id.as_str()
                        || queue_source.as_deref() == Some(item.id.as_str());
                    let available = online
                        || item.id == DOWNLOADS_ID
                        || crate::local_library::is_local(&item.id)
                        || (cacheable && self.offline_cached.contains(&item.id));
                    let downloaded = item_is_downloaded(&self.core, item);
                    render_item_row(
                        page.clone(),
                        self.core.clone(),
                        self.root.clone(),
                        &theme,
                        item.clone(),
                        key,
                        available,
                        playing,
                        downloaded,
                    )
                })
                .collect();
            div().v_flex().gap_1().w_full().children(rows).into_any_element()
        };
        div().v_flex().gap_3().w_full().child(header).child(body).into_any_element()
    }
}

impl Render for LibraryPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme_for(cx);
        let online = self.core.online.is_online();
        let tab_bar = TabBar::new("library-tabs")
            .selected_index(match self.tab {
                LibraryTab::Library => 0,
                LibraryTab::Uploads => 1,
            })
            .children([ComponentTab::new().label(tr!("Library")), ComponentTab::new().label(tr!("Uploads"))])
            .pill()
            .small()
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                this.tab = if *index == 0 { LibraryTab::Library } else { LibraryTab::Uploads };
                cx.notify();
            }));

        let mut actions: Vec<AnyElement> = Vec::new();
        if self.tab == LibraryTab::Library {
            let page_sort = cx.entity();
            let current_sort = self.sort;
            let sort_label = crate::i18n::gettext(SORT_LABELS[self.sort as usize]);
            let sort_button = Button::new("library-sort")
                .ghost()
                .small()
                .rounded_full()
                .label(sort_label)
                .icon(icon(IconName::ArrowUpDown, 14.0, theme.dim_fg))
                .tooltip("Sort")
                .dropdown_menu(move |menu, _, _| {
                    let mut menu = menu;
                    for (index, label) in SORT_LABELS.iter().enumerate() {
                        let page_cb = page_sort.clone();
                        let label = crate::i18n::gettext(*label);
                        menu = menu.item(
                            PopupMenuItem::new(label)
                                .checked(index == current_sort as usize)
                                .on_click(move |_, _, cx| {
                                    let _ = page_cb.update(cx, |this, cx| this.set_sort(index as u32, cx));
                                }),
                        );
                    }
                    menu
                });
            actions.push(sort_button.into_any_element());

            let next_icon = if self.view_mode == ViewMode::Grid { IconName::LayoutList } else { IconName::LayoutGrid };
            let next_tip = if self.view_mode == ViewMode::Grid {
                "Switch to list view"
            } else {
                "Switch to grid view"
            };
            let page_view = cx.entity();
            actions.push(
                icon_button(
                    "library-view-toggle",
                    next_icon,
                    17.0,
                    theme.dim_fg,
                    Some(next_tip),
                    move |_, _, cx| {
                        let _ = page_view.update(cx, |this, cx| this.toggle_view(cx));
                    },
                )
                .into_any_element(),
            );
        } else {
            let root_all = self.root.clone();
            actions.push(
                icon_button(
                    "library-all-uploads",
                    IconName::ListMusic,
                    18.0,
                    if online { theme.fg } else { theme.dim_fg },
                    Some("All Uploaded Songs"),
                    move |_, _, cx| {
                        root_all.update(cx, |root, cx| root.open_uploads(cx));
                    },
                )
                .disabled(!online)
                .into_any_element(),
            );
            let root_upload = self.root.clone();
            actions.push(
                icon_button(
                    "library-upload-songs",
                    IconName::Upload,
                    18.0,
                    if online { theme.fg } else { theme.dim_fg },
                    Some("Upload Songs"),
                    move |_, window, cx| {
                        root_up_upload(&root_upload, window, cx);
                    },
                )
                .disabled(!online)
                .into_any_element(),
            );
        }

        let header = div()
            .h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .px(px(24.))
            .py(px(12.))
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.view_bg)
            .child(tab_bar)
            .child(div().flex_1())
            .children(actions);

        let playlists = visible_items(&self.playlists, self.sort, &self.query);
        let albums = visible_items(&self.albums, self.sort, &self.query);
        let artists = visible_items(&self.artists, self.sort, &self.query);
        let upload_albums = visible_items(&self.upload_albums, self.sort, &self.query);
        let upload_artists = visible_items(&self.upload_artists, self.sort, &self.query);

        let mut content: Vec<AnyElement> = Vec::new();

        if let Some(message) = self.error.clone() {
            let page_retry = cx.entity();
            content.push(
                div()
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .w_full()
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(10.))
                    .bg(theme.card_bg)
                    .child(icon(IconName::TriangleAlert, 16.0, theme.warning))
                    .child(div().flex_1().text_size(px(13.)).text_color(theme.dim_fg).child(message))
                    .child(
                        Button::new("library-retry")
                            .ghost()
                            .small()
                            .label(tr!("Retry"))
                            .on_click(move |_, _, cx| {
                                let _ = page_retry.update(cx, |this, cx| this.refresh(cx));
                            }),
                    )
                    .into_any_element(),
            );
        }

        if self.loading {
            content.push(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(spinner(&theme))
                    .child(div().text_size(px(13.)).text_color(theme.dim_fg).child(tr!("Refreshing Library...")))
                    .into_any_element(),
            );
        }

        let mut any_section = false;
        match self.tab {
            LibraryTab::Library => {
                if !playlists.is_empty() {
                    content.push(self.section(cx, tr!("Playlists"), "playlists", playlists, true, true));
                    any_section = true;
                }
                if !albums.is_empty() {
                    content.push(self.section(cx, tr!("Albums"), "albums", albums, true, false));
                    any_section = true;
                }
                if !artists.is_empty() {
                    content.push(self.section(cx, tr!("Artists"), "artists", artists, false, false));
                    any_section = true;
                }
                if !any_section && !self.loading {
                    if !self.query.is_empty() {
                        content.push(
                            status_block(
                                IconName::Search,
                                tr!("No results"),
                                tr!("Nothing in your library matches your search."),
                                &theme,
                                None,
                            )
                            .into_any_element(),
                        );
                    } else {
                        content.push(
                            status_block(
                                IconName::Library,
                                tr!("Your library is empty"),
                                tr!("Playlists and albums you save appear here."),
                                &theme,
                                None,
                            )
                            .into_any_element(),
                        );
                    }
                }
            }
            LibraryTab::Uploads => {
                if !upload_albums.is_empty() {
                    content.push(self.section(cx, tr!("Albums"), "upload-albums", upload_albums, true, false));
                    any_section = true;
                }
                if !upload_artists.is_empty() {
                    content.push(self.section(cx, tr!("Artists"), "upload-artists", upload_artists, false, false));
                    any_section = true;
                }
                if !any_section && !self.loading {
                    if self.query.is_empty() {
                        content.push(
                            status_block(
                                IconName::Upload,
                                tr!("No uploaded music"),
                                tr!("Songs you upload to YouTube Music appear here."),
                                &theme,
                                None,
                            )
                            .into_any_element(),
                        );
                    } else {
                        content.push(
                            status_block(
                                IconName::Search,
                                tr!("No results"),
                                tr!("Nothing in your uploads matches your search."),
                                &theme,
                                None,
                            )
                            .into_any_element(),
                        );
                    }
                }
            }
        }

        div().v_flex().size_full().bg(theme.view_bg).child(header).child(
            div().id("library-scroll").flex_1().min_h_0().overflow_y_scroll().child(
                div()
                    .v_flex()
                    .w_full()
                    .max_w(px(1124.))
                    .mx_auto()
                    .px(px(24.))
                    .pt(px(16.))
                    .pb(px(32.))
                    .gap_6()
                    .children(content),
            ),
        )
    }
}

fn root_up_upload(root: &Entity<AppRoot>, window: &mut Window, cx: &mut App) {
    root.update(cx, |root, cx| root.pick_uploads(window, cx));
}

fn render_item_card(
    page: Entity<LibraryPage>,
    core: CoreRef,
    root: Entity<AppRoot>,
    theme: &AppTheme,
    item: MediaItem,
    section_key: &'static str,
    available: bool,
    playing: bool,
    downloaded: bool,
) -> AnyElement {
    let title = item.shown_title();
    let subtitle = card_subtitle(&item);
    let cover: AnyElement = if item.id == DOWNLOADS_ID {
        div()
            .size(px(152.))
            .rounded(px(10.))
            .bg(theme.window_bg)
            .flex()
            .items_center()
            .justify_center()
            .child(icon(IconName::FolderDown, 52.0, theme.accent_text))
            .into_any_element()
    } else if let Some(url) = item.thumb.as_deref().filter(|url| !url.is_empty()) {
        cover_art(&core.cover, url, "", 152.0, 10.0, theme.window_bg, theme.dim_fg)
    } else {
        div()
            .size(px(152.))
            .rounded(px(10.))
            .bg(theme.window_bg)
            .flex()
            .items_center()
            .justify_center()
            .child(icon(placeholder_icon(&item), 48.0, theme.dim_fg))
            .into_any_element()
    };
    let cover = div().relative().size(px(152.)).flex_none().child(cover).when(downloaded, |this| {
        this.child(
            div()
                .absolute()
                .bottom(px(6.))
                .right(px(6.))
                .size(px(22.))
                .rounded_full()
                .bg(theme.window_bg)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(IconName::FolderDown, 13.0, theme.accent_text)),
        )
    });

    let card_bg = if playing { theme.playing_bg } else { theme.card_bg };
    let hover_bg = theme.card_hover;
    let title_color = if playing { theme.playing_fg } else { theme.fg };
    let page_click = page.clone();
    let item_click = item.clone();
    let page_menu = page;
    let item_menu = item.clone();
    let core_menu = core.clone();
    let root_menu = root;
    let base = div()
        .id(SharedString::from(format!("library-card-{section_key}-{}", item.id)))
        .v_flex()
        .gap_1()
        .w(px(160.))
        .flex_none()
        .p(px(4.))
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(if playing { theme.accent } else { gpui_kit::transparent_black() })
        .bg(card_bg)
        .hover(move |style| style.bg(hover_bg))
        .child(cover)
        .child(
            div()
                .px(px(4.))
                .pt(px(2.))
                .w_full()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(title_color)
                .line_clamp(2)
                .child(title),
        )
        .when(!subtitle.is_empty(), |this| {
            this.child(
                div()
                    .px(px(4.))
                    .pb(px(2.))
                    .w_full()
                    .text_size(px(12.))
                    .text_color(theme.dim_fg)
                    .truncate()
                    .child(subtitle),
            )
        });

    if available {
        base.cursor_pointer()
            .on_click(move |_, _, cx| {
                let item = item_click.clone();
                let _ = page_click.update(cx, |this, cx| this.activate(&item, cx));
            })
            .context_menu(move |menu, _, _| {
                build_library_menu(menu, page_menu.clone(), core_menu.clone(), root_menu.clone(), item_menu.clone())
            })
            .into_any_element()
    } else {
        base.opacity(0.4).into_any_element()
    }
}

fn render_item_row(
    page: Entity<LibraryPage>,
    core: CoreRef,
    root: Entity<AppRoot>,
    theme: &AppTheme,
    item: MediaItem,
    section_key: &'static str,
    available: bool,
    playing: bool,
    downloaded: bool,
) -> AnyElement {
    let title = item.shown_title();
    let subtitle = row_subtitle(&item);
    let cover: AnyElement = if item.id == DOWNLOADS_ID {
        div()
            .size(px(44.))
            .flex_none()
            .rounded(px(8.))
            .bg(theme.window_bg)
            .flex()
            .items_center()
            .justify_center()
            .child(icon(IconName::FolderDown, 20.0, theme.accent_text))
            .into_any_element()
    } else if let Some(url) = item.thumb.as_deref().filter(|url| !url.is_empty()) {
        cover_art(&core.cover, url, "", 44.0, 8.0, theme.window_bg, theme.dim_fg)
    } else {
        div()
            .size(px(44.))
            .flex_none()
            .rounded(px(8.))
            .bg(theme.window_bg)
            .flex()
            .items_center()
            .justify_center()
            .child(icon(placeholder_icon(&item), 20.0, theme.dim_fg))
            .into_any_element()
    };

    let title_row = div()
        .h_flex()
        .items_center()
        .gap_2()
        .w_full()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(14.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if playing { theme.playing_fg } else { theme.fg })
                .truncate()
                .child(title),
        )
        .when(item.explicit, |this| this.child(explicit_badge(theme)))
        .when(downloaded, |this| this.child(icon(IconName::FolderDown, 14.0, theme.accent_text)));

    let hover_bg = theme.card_hover;
    let row_bg = if playing { theme.playing_bg } else { theme.card_bg };
    let page_click = page.clone();
    let item_click = item.clone();
    let page_menu = page;
    let item_menu = item.clone();
    let core_menu = core;
    let root_menu = root;
    let base = div()
        .id(SharedString::from(format!("library-row-{section_key}-{}", item.id)))
        .h_flex()
        .gap_3()
        .w_full()
        .px(px(10.))
        .py(px(6.))
        .rounded(px(ROW_RADIUS))
        .border_1()
        .border_color(if playing { theme.accent } else { gpui_kit::transparent_black() })
        .bg(row_bg)
        .hover(move |style| style.bg(hover_bg))
        .child(cover)
        .child(
            div()
                .v_flex()
                .gap_1()
                .flex_1()
                .min_w_0()
                .child(title_row)
                .when(!subtitle.is_empty(), |this| {
                    this.child(
                        div()
                            .w_full()
                            .text_size(px(12.))
                            .text_color(theme.dim_fg)
                            .truncate()
                            .child(subtitle),
                    )
                }),
        );

    if available {
        base.cursor_pointer()
            .on_click(move |_, _, cx| {
                let item = item_click.clone();
                let _ = page_click.update(cx, |this, cx| this.activate(&item, cx));
            })
            .context_menu(move |menu, _, _| {
                build_library_menu(menu, page_menu.clone(), core_menu.clone(), root_menu.clone(), item_menu.clone())
            })
            .into_any_element()
    } else {
        base.opacity(0.4).into_any_element()
    }
}

fn build_library_menu(
    mut menu: PopupMenu,
    page: Entity<LibraryPage>,
    core: CoreRef,
    root: Entity<AppRoot>,
    item: MediaItem,
) -> PopupMenu {
    if item.to_track().is_some() {
        return build_playable_menu(menu, page, core, root, item);
    }

    let online = core.online.is_online();
    let is_artist = item.kind == ItemKind::Artist;
    let on_device = is_on_device_item(&item);

    if !is_artist && (online || on_device) && !item.id.is_empty() {
        for (label, mode) in [
            (tr!("Play"), CollectionMode::Play),
            (tr!("Play Next"), CollectionMode::Next),
            (tr!("Add to Queue"), CollectionMode::Queue),
        ] {
            let page_cb = page.clone();
            let item_cb = item.clone();
            menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                let item = item_cb.clone();
                let _ = page_cb.update(cx, |this, cx| this.start_collection(item, mode, cx));
            }));
        }
    }

    if !is_artist && !item.id.is_empty() && core.downloads.downloaded_count() > 0 {
        let item_cb = item.clone();
        let core_cb = core.clone();
        let root_cb = root.clone();
        menu = menu.item(PopupMenuItem::new(tr!("Remove All Downloads")).on_click(move |_, window, cx| {
            request_remove_collection_downloads(item_cb.clone(), core_cb.clone(), root_cb.clone(), window, cx);
        }));
    }

    if !is_artist && online && !on_device && !item.id.is_empty() {
        let page_cb = page.clone();
        let item_cb = item.clone();
        menu = menu.item(PopupMenuItem::new(tr!("Download All")).on_click(move |_, _, cx| {
            let item = item_cb.clone();
            let _ = page_cb.update(cx, |this, cx| this.start_download_collection(item, cx));
        }));
    }

    let open_label = if item.id == DOWNLOADS_ID {
        tr!("Open Downloads")
    } else {
        match item.kind {
            ItemKind::Album => tr!("Open Album"),
            ItemKind::Playlist => tr!("Open Playlist"),
            _ => tr!("Go to Artist"),
        }
    };
    let root_open = root.clone();
    let item_open = item.clone();
    menu = menu.item(PopupMenuItem::new(open_label).on_click(move |_, _, cx| {
        let item = item_open.clone();
        let root = root_open.clone();
        if item.id == DOWNLOADS_ID {
            root.update(cx, |root, cx| root.open_downloads(cx));
            return;
        }
        match item.kind {
            ItemKind::Album => {
                let (id, title, thumb) = (item.id.clone(), item.title.clone(), item.thumb.clone());
                root.update(cx, |root, cx| root.open_playlist(id, title, thumb, true, cx));
            }
            ItemKind::Playlist => {
                let (id, title, thumb) = (item.id.clone(), item.title.clone(), item.thumb.clone());
                root.update(cx, |root, cx| root.open_playlist(id, title, thumb, false, cx));
            }
            ItemKind::Artist if is_upload_artist(&item) => {
                let (id, title) = (item.id.clone(), item.title.clone());
                root.update(cx, |root, cx| root.open_upload_artist(id, title, cx));
            }
            ItemKind::Artist => {
                let (id, title) = (item.id.clone(), item.title.clone());
                root.update(cx, |root, cx| root.open_artist(Some(id), title, cx));
            }
            _ => {}
        }
    }));

    if !is_artist {
        if let Some(artist) = item.artists.iter().find(|artist| artist.id.is_some()) {
            let root_cb = root.clone();
            let id = artist.id.clone().unwrap_or_default();
            let name = artist.name.clone();
            menu = menu.item(PopupMenuItem::new(tr!("Go to Artist")).on_click(move |_, _, cx| {
                root_cb.update(cx, |root, cx| root.open_artist(Some(id.clone()), name.clone(), cx));
            }));
        }
    }

    if online && !on_device && !item.id.is_empty() {
        let page_cb = page.clone();
        let item_cb = item.clone();
        menu = menu.item(PopupMenuItem::new(tr!("Start Radio")).on_click(move |_, _, cx| {
            let item = item_cb.clone();
            let _ = page_cb.update(cx, |this, cx| {
                if is_artist {
                    this.start_artist_radio(item, cx)
                } else {
                    this.start_collection_radio(item, cx)
                }
            });
        }));
    }

    if !on_device {
        let url = match item.kind {
            ItemKind::Playlist => format!("https://music.youtube.com/playlist?list={}", item.id),
            ItemKind::Album => format!("https://music.youtube.com/browse/{}", item.id),
            _ => format!("https://music.youtube.com/channel/{}", item.id),
        };
        let root_cb = root.clone();
        menu = menu.item(PopupMenuItem::new(tr!("Copy Link")).on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
            root_cb.update(cx, |root, cx| root.toast(tr!("Link copied"), cx));
        }));
    }

    let mut extras: Vec<PopupMenuItem> = Vec::new();
    let signed_in = core.net.client().is_authenticated();
    let is_local_id = crate::local_library::is_local(&item.id);

    if item.kind == ItemKind::Playlist && is_local_id && item.id != crate::local_library::LIKED_ID {
        let page_cb = page.clone();
        let core_cb = core.clone();
        let root_cb = root.clone();
        let id = item.id.clone();
        let title = item.title.clone();
        extras.push(PopupMenuItem::new(tr!("Delete Playlist")).danger().on_click(move |_, window, cx| {
            let id = id.clone();
            let title = title.clone();
            let body = tr!(
                "Are you sure you want to delete \"{title}\"?\nThis action cannot be undone.",
                title = title
            );
            let heading = tr!("Delete Playlist?");
            let ok = tr!("Delete");
            let page2 = page_cb.clone();
            let core2 = core_cb.clone();
            let root2 = root_cb.clone();
            crate::ui::account_dialogs::confirm(window, cx, &heading, &body, &ok, true, move |_window, cx| {
                core2.local.delete(&id);
                root2.update(cx, |root, cx| root.toast(tr!("Playlist deleted"), cx));
                let _ = page2.update(cx, |this, cx| this.refresh_local(cx));
            });
        }));
    } else if !signed_in {
        if item.kind != ItemKind::Artist && core.local.is_saved(&item.id) {
            let item_cb = item.clone();
            let core_cb = core.clone();
            let root_cb = root.clone();
            let page_cb = page.clone();
            extras.push(PopupMenuItem::new(tr!("Remove from Library")).danger().on_click(move |_, _, cx| {
                let item = item_cb.clone();
                core_cb.local.set_saved(&item, false);
                root_cb.update(cx, |root, cx| root.toast(tr!("Removed from library"), cx));
                let _ = page_cb.update(cx, |this, cx| this.refresh_local(cx));
            }));
        }
        if item.kind == ItemKind::Artist && core.local.is_subscribed(&item.id) {
            let item_cb = item.clone();
            let core_cb = core.clone();
            let page_cb = page.clone();
            extras.push(PopupMenuItem::new(tr!("Unsubscribe")).danger().on_click(move |_, _, cx| {
                core_cb.local.set_subscribed(&item_cb, false);
                let _ = page_cb.update(cx, |this, cx| this.refresh_local(cx));
            }));
        }
    } else if is_upload_album(&item) {
        let page_cb = page.clone();
        let id = item.id.clone();
        let title = item.title.clone();
        extras.push(PopupMenuItem::new(tr!("Delete Album")).danger().on_click(move |_, window, cx| {
            let id = id.clone();
            let title = title.clone();
            let body = tr!(
                "Are you sure you want to delete \"{title}\"?\nThis cannot be undone.",
                title = title
            );
            let heading = tr!("Delete Upload?");
            let ok = tr!("Delete");
            let page2 = page_cb.clone();
            let id2 = id.clone();
            crate::ui::account_dialogs::confirm(window, cx, &heading, &body, &ok, true, move |_window, cx| {
                let id_call = id2.clone();
                let _ = page2.update(cx, |this, cx| this.delete_upload_entity(id_call, cx));
            });
        }));
    } else if item.kind == ItemKind::Playlist && item.id != DOWNLOADS_ID {
        if owns_playlist(account_name(&core).as_deref(), &item) {
            let page_cb = page.clone();
            let id = item.id.clone();
            let title = item.title.clone();
            extras.push(PopupMenuItem::new(tr!("Delete Playlist")).danger().on_click(move |_, window, cx| {
                let id = id.clone();
                let title = title.clone();
                let body = tr!(
                    "Are you sure you want to delete \"{title}\"?\nThis action cannot be undone.",
                    title = title
                );
                let heading = tr!("Delete Playlist?");
                let ok = tr!("Delete");
                let page2 = page_cb.clone();
                let id2 = id.clone();
                crate::ui::account_dialogs::confirm(window, cx, &heading, &body, &ok, true, move |_window, cx| {
                    let id_call = id2.clone();
                    let _ = page2.update(cx, |this, cx| this.delete_remote_playlist(id_call, cx));
                });
            }));
        } else {
            let page_cb = page.clone();
            let item_cb = item.clone();
            extras.push(PopupMenuItem::new(tr!("Remove from Library")).danger().on_click(move |_, _, cx| {
                let item = item_cb.clone();
                let _ = page_cb.update(cx, |this, cx| this.remove_remote_playlist(item, cx));
            }));
        }
    } else if item.kind == ItemKind::Artist {
        let page_cb = page.clone();
        let item_cb = item.clone();
        extras.push(PopupMenuItem::new(tr!("Unsubscribe")).danger().on_click(move |_, _, cx| {
            let item = item_cb.clone();
            let _ = page_cb.update(cx, |this, cx| this.unsubscribe_remote_artist(item, cx));
        }));
    }

    if !extras.is_empty() {
        menu = menu.separator();
        for extra in extras {
            menu = menu.item(extra);
        }
    }
    menu
}

fn build_playable_menu(
    mut menu: PopupMenu,
    _page: Entity<LibraryPage>,
    core: CoreRef,
    root: Entity<AppRoot>,
    item: MediaItem,
) -> PopupMenu {
    let Some(track) = item.to_track() else {
        return menu;
    };
    let online = core.online.is_online();
    let vid = track.video_id.0.clone();

    let core_play = core.clone();
    let item_play = item.clone();
    let track_play = track.clone();
    menu = menu.item(PopupMenuItem::new(tr!("Play")).on_click(move |_, _, _| {
        let source = QueueSource::new(item_play.id.clone(), item_play.title.clone());
        core_play.player.play_tracks(vec![track_play.clone()], 0, false, Some(source), false);
    }));

    let core_next = core.clone();
    let track_next = track.clone();
    let root_next = root.clone();
    menu = menu.item(PopupMenuItem::new(tr!("Play Next")).on_click(move |_, _, cx| {
        core_next.player.add_to_queue(vec![track_next.clone()], true);
        root_next.update(cx, |root, cx| root.toast(tr!("Playing next"), cx));
    }));

    let core_queue = core.clone();
    let track_queue = track.clone();
    let root_queue = root.clone();
    menu = menu.item(PopupMenuItem::new(tr!("Add to Queue")).on_click(move |_, _, cx| {
        core_queue.player.add_to_queue(vec![track_queue.clone()], false);
        root_queue.update(cx, |root, cx| root.toast(tr!("Added to queue"), cx));
    }));

    if let Some(artist) = track.artists.iter().find(|artist| artist.id.is_some()) {
        let root_cb = root.clone();
        let id = artist.id.clone().unwrap_or_default();
        let name = artist.name.clone();
        menu = menu.item(PopupMenuItem::new(tr!("Go to Artist")).on_click(move |_, _, cx| {
            root_cb.update(cx, |root, cx| root.open_artist(Some(id.clone()), name.clone(), cx));
        }));
    }
    if let Some(album) = track.album.as_ref().filter(|album| album.id.is_some()) {
        let root_cb = root.clone();
        let id = album.id.clone().unwrap_or_default();
        let name = album.name.clone();
        let thumb = track.thumb.clone();
        menu = menu.item(PopupMenuItem::new(tr!("Go to Album")).on_click(move |_, _, cx| {
            root_cb.update(cx, |root, cx| root.open_playlist(id.clone(), name.clone(), thumb.clone(), true, cx));
        }));
    }

    if online && !vid.is_empty() {
        let core_cb = core.clone();
        let root_cb = root.clone();
        let title = track.title.clone();
        let vid_cb = vid.clone();
        menu = menu.item(PopupMenuItem::new(tr!("Start Radio")).on_click(move |_, _, cx| {
            core_cb.player.start_radio(Some(vid_cb.clone()), None, &title);
            root_cb.update(cx, |root, cx| root.toast(tr!("Starting radio..."), cx));
        }));
    }

    let core_playlist = core.clone();
    let root_playlist = root.clone();
    let tracks_playlist = vec![track.clone()];
    menu = menu.item(PopupMenuItem::new(tr!("Add to Playlist…")).on_click(move |_, window, cx| {
        crate::ui::playlist_dialogs::open_add_to_playlist(
            core_playlist.clone(),
            root_playlist.clone(),
            tracks_playlist.clone(),
            window,
            cx,
        );
    }));

    if !vid.is_empty() {
        if core.downloads.is_downloaded(&vid) {
            let core_cb = core.clone();
            let root_cb = root.clone();
            let vid_cb = vid.clone();
            menu = menu.item(PopupMenuItem::new(tr!("Remove Download")).on_click(move |_, _, cx| {
                core_cb.downloads.delete(&vid_cb);
                root_cb.update(cx, |root, cx| root.toast(tr!("Download removed"), cx));
            }));
        } else if online {
            let core_cb = core.clone();
            let root_cb = root.clone();
            let track_cb = track.clone();
            let id = item.id.clone();
            menu = menu.item(PopupMenuItem::new(tr!("Download")).on_click(move |_, _, cx| {
                core_cb.downloads.queue_tracks(vec![track_cb.clone()], "", &id);
                root_cb.update(cx, |root, cx| root.toast(tr!("Downloading..."), cx));
            }));
        }

        let root_cb = root.clone();
        let vid_link = vid.clone();
        menu = menu.item(PopupMenuItem::new(tr!("Copy Link")).on_click(move |_, _, cx| {
            let url = format!("https://music.youtube.com/watch?v={}", crate::net::twins::preferred_id(&vid_link));
            cx.write_to_clipboard(ClipboardItem::new_string(url));
            root_cb.update(cx, |root, cx| root.toast(tr!("Link copied"), cx));
        }));
    }

    menu
}

fn request_remove_collection_downloads(
    item: MediaItem,
    core: CoreRef,
    root: Entity<AppRoot>,
    window: &mut Window,
    cx: &mut App,
) {
    let cached = if is_on_device_item(&item) {
        Some(device_tracks(&core, &item))
    } else {
        core.net
            .caches()
            .disk()
            .get(&item.id)
            .map(|cached| cached.tracks)
            .filter(|tracks| !tracks.is_empty())
    };
    if let Some(tracks) = cached {
        confirm_remove_downloads(window, cx, &core, &root, &tracks);
        return;
    }
    if !core.online.is_online() {
        root.update(cx, |root, cx| root.toast(tr!("Nothing here is downloaded"), cx));
        return;
    }
    root.update(cx, |root, cx| root.toast(tr!("Loading..."), cx));
    let api: Arc<dyn Browse> = core.net.client().api();
    let wanted = item.clone();
    let handle = core.net.spawn(async move { collection_tracks(&*api, &wanted).await.0 });
    let core_cb = core.clone();
    let root_cb = root.clone();
    window
        .spawn(cx, async move |cx| {
            let tracks = handle.await.unwrap_or_default();
            let _ = cx.update(|window, cx| {
                confirm_remove_downloads(window, cx, &core_cb, &root_cb, &tracks);
            });
        })
        .detach();
}

fn confirm_remove_downloads(
    window: &mut Window,
    cx: &mut App,
    core: &CoreRef,
    root: &Entity<AppRoot>,
    tracks: &[Track],
) {
    let ids: Vec<String> = tracks
        .iter()
        .map(|track| track.video_id.0.clone())
        .filter(|id| core.downloads.is_downloaded(id))
        .collect();
    if ids.is_empty() {
        root.update(cx, |root, cx| root.toast(tr!("Nothing here is downloaded"), cx));
        return;
    }
    let count = ids.len();
    let title = trn!("Remove {n} Download?", "Remove {n} Downloads?", count);
    let body = tr!("The files are deleted from this device. The songs stay in your library and playlists.");
    let ok = tr!("Remove");
    let core_cb = core.clone();
    let root_cb = root.clone();
    crate::ui::account_dialogs::confirm(window, cx, &title, &body, &ok, true, move |_window, cx| {
        for id in &ids {
            core_cb.downloads.delete(id);
        }
        root_cb.update(cx, |root, cx| {
            root.toast(trn!("Removed {n} download", "Removed {n} downloads", count), cx);
        });
    });
}

async fn collection_tracks(api: &dyn Browse, item: &MediaItem) -> (Vec<Track>, Option<String>) {
    let fetched = if item.kind == ItemKind::Album && is_upload_album(item) {
        crate::net::playlists::get_upload_album(api, &item.id).await
    } else if item.kind == ItemKind::Album && item.id.starts_with("MPRE") {
        crate::net::playlists::get_album(api, &item.id).await
    } else {
        crate::net::playlists::get_playlist(api, item.playlist_id.as_deref().unwrap_or(&item.id), None).await
    };
    match fetched {
        Ok(mut details) => {
            if item.kind == ItemKind::Album {
                let cover = details.thumbnails.last().cloned().or_else(|| item.thumb.clone());
                for track in details.tracks.iter_mut().filter(|track| track.thumb.is_none()) {
                    track.thumb = cover.clone();
                }
            }
            (details.tracks, details.audio_playlist_id)
        }
        Err(err) => {
            tracing::warn!(%err, id = %item.id, "loading the collection failed");
            (Vec::new(), None)
        }
    }
}

fn is_on_device_item(item: &MediaItem) -> bool {
    item.kind == ItemKind::Playlist && (crate::local_library::is_local(&item.id) || item.id == DOWNLOADS_ID)
}

fn device_tracks(core: &CoreRef, item: &MediaItem) -> Vec<Track> {
    if item.id == DOWNLOADS_ID {
        return core.downloads.all().into_iter().map(|entry| entry.track()).collect();
    }
    core.local.details(&item.id).map(|details| details.tracks).unwrap_or_default()
}

fn seed_playlist(playlist_id: &str) -> String {
    if playlist_id.starts_with("RD") {
        playlist_id.to_owned()
    } else {
        format!("RDAMPL{playlist_id}")
    }
}

fn is_upload_album(item: &MediaItem) -> bool {
    item.kind == ItemKind::Album && item.id.starts_with("FEmusic_library_privately_owned_release")
}

fn is_upload_artist(item: &MediaItem) -> bool {
    item.kind == ItemKind::Artist && item.id.starts_with("FEmusic_library_privately_owned_artist")
}

fn account_name(core: &CoreRef) -> Option<String> {
    match core.net.client().auth_state() {
        AuthState::Authenticated(info) => Some(info.name),
        _ => None,
    }
}

fn owns_playlist(account: Option<&str>, item: &MediaItem) -> bool {
    let Some(account) = account.filter(|name| !name.is_empty()) else {
        return false;
    };
    if ["LM", "SE", "SS", "VLLM"].contains(&item.id.as_str()) {
        return false;
    }
    if !(item.id.starts_with("PL") || item.id.starts_with("VL")) {
        return false;
    }
    match item.artists.first() {
        Some(author) => author.name == account,
        None => true,
    }
}

fn library_file(paths: &crate::paths::Paths) -> PathBuf {
    paths.data_dir.join("library_cache.json")
}

fn read_library(paths: &crate::paths::Paths) -> SavedLibrary {
    std::fs::read(library_file(paths))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_library(paths: &crate::paths::Paths, library: SavedLibrary) {
    let path = library_file(paths);
    std::thread::spawn(move || match serde_json::to_vec(&library) {
        Ok(bytes) => {
            if let Err(err) = std::fs::write(&path, bytes) {
                tracing::debug!(%err, "library cache not saved");
            }
        }
        Err(err) => tracing::debug!(%err, "library cache not encoded"),
    });
}

fn forget_library(paths: &crate::paths::Paths) {
    let _ = std::fs::remove_file(library_file(paths));
}

fn downloads_entry() -> MediaItem {
    MediaItem {
        kind: ItemKind::Playlist,
        id: DOWNLOADS_ID.to_owned(),
        title: tr!("Downloads"),
        description: Some(tr!("Downloaded songs")),
        ..MediaItem::default()
    }
}

fn with_local_items(core: &CoreRef, remote: Vec<MediaItem>) -> Vec<MediaItem> {
    let mut items = remote;
    let signed_out = matches!(core.net.client().auth_state(), AuthState::Anonymous);
    let mut local_items = core.local.items();
    if !signed_out && core.local.liked().is_empty() {
        local_items.retain(|item| item.id != crate::local_library::LIKED_ID);
    }
    if !core.net.client().is_authenticated() {
        local_items.extend(
            core.local
                .saved_items()
                .into_iter()
                .filter(|item| item.kind == ItemKind::Playlist),
        );
    }

    let mut out = Vec::new();
    if !items.is_empty() {
        out.push(items.remove(0));
    } else if !local_items.is_empty() {
        out.push(local_items.remove(0));
    }
    out.push(downloads_entry());
    out.extend(local_items);
    out.extend(items);
    out
}

fn saved_albums(core: &CoreRef) -> Vec<MediaItem> {
    core.local
        .saved_items()
        .into_iter()
        .filter(|item| item.kind == ItemKind::Album)
        .collect()
}

fn visible_items(items: &[MediaItem], sort: u32, query: &str) -> Vec<MediaItem> {
    let mut indexed: Vec<(usize, &MediaItem)> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| matches_query(item, query))
        .collect();
    indexed.sort_by(|(left_index, left), (right_index, right)| {
        compare_rows(sort, *left, *left_index as u32, *right, *right_index as u32)
    });
    indexed.into_iter().map(|(_, item)| item.clone()).collect()
}

fn compare_rows(sort: u32, a: &MediaItem, a_pos: u32, b: &MediaItem, b_pos: u32) -> Ordering {
    let pinned_a = PINNED.contains(&a.id.as_str());
    let pinned_b = PINNED.contains(&b.id.as_str());
    let title_a = a.title.to_lowercase();
    let title_b = b.title.to_lowercase();
    let order = match sort {
        1 => b_pos.cmp(&a_pos),
        2 => title_a.cmp(&title_b),
        3 => title_b.cmp(&title_a),
        _ => a_pos.cmp(&b_pos),
    };
    pinned_b
        .cmp(&pinned_a)
        .then(if pinned_a && pinned_b { a_pos.cmp(&b_pos) } else { order })
}

fn matches_query(item: &MediaItem, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    if item.title.to_lowercase().contains(query) {
        return true;
    }
    item.kind == ItemKind::Album && item.artists_text().to_lowercase().contains(query)
}

fn item_is_downloaded(core: &CoreRef, item: &MediaItem) -> bool {
    if item.id == DOWNLOADS_ID {
        return core.downloads.downloaded_count() > 0;
    }
    item.to_track().is_some() && core.downloads.is_downloaded(&item.id)
}

fn placeholder_icon(item: &MediaItem) -> IconName {
    if item.id == DOWNLOADS_ID {
        return IconName::FolderDown;
    }
    match item.kind {
        ItemKind::Album => IconName::Disc3,
        ItemKind::Artist => IconName::CircleUser,
        ItemKind::Playlist => IconName::ListMusic,
        _ => IconName::Music,
    }
}

fn card_subtitle(item: &MediaItem) -> String {
    if item.id == DOWNLOADS_ID {
        return item.description.clone().unwrap_or_default();
    }
    match item.kind {
        ItemKind::Playlist if item.id.len() == 2 || crate::local_library::is_local(&item.id) => {
            crate::i18n::youtube(item.description.as_deref().unwrap_or_default())
        }
        ItemKind::Playlist => item.count.as_deref().map(songs_text).unwrap_or_default(),
        ItemKind::Album => album_subtitle(item),
        ItemKind::Artist => artist_subtitle(item),
        _ => item.detail(),
    }
}

fn row_subtitle(item: &MediaItem) -> String {
    if item.id == DOWNLOADS_ID {
        return item.description.clone().unwrap_or_default();
    }
    match item.kind {
        ItemKind::Playlist if item.id.len() == 2 => {
            let mut text = tr!("Automatic Playlist");
            if let Some(count) = &item.count {
                text.push_str(&format!(" \u{b7} {}", songs_text(count)));
            }
            text
        }
        ItemKind::Playlist if crate::local_library::is_local(&item.id) => {
            crate::i18n::youtube(item.description.as_deref().unwrap_or_default())
        }
        ItemKind::Playlist => item.count.as_deref().map(songs_text).unwrap_or_default(),
        ItemKind::Album => album_subtitle(item),
        ItemKind::Artist => artist_subtitle(item),
        _ => item.detail(),
    }
}

fn album_subtitle(item: &MediaItem) -> String {
    let mut parts = Vec::new();
    let artists = item.artists_text();
    if !artists.is_empty() {
        parts.push(artists);
    }
    parts.push(item.item_type.clone().unwrap_or_else(|| tr!("Album")));
    if let Some(year) = &item.year {
        parts.push(year.clone());
    }
    parts.join(" \u{b7} ")
}

fn songs_text(count: &str) -> String {
    match count.parse::<u64>() {
        Ok(n) => trn!("{n} song", "{n} songs", n),
        Err(_) => tr!("{count} songs", count = count),
    }
}

fn is_bare_count(text: &str) -> bool {
    let text = text.trim();
    let digits = text.trim_end_matches(['K', 'M', 'B', 'k', 'm', 'b']).trim_end();
    !digits.is_empty()
        && text.len() - digits.len() <= 2
        && digits.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | ','))
}

fn artist_subtitle(item: &MediaItem) -> String {
    match &item.subscribers {
        Some(subs) if is_bare_count(subs) => tr!("{count} subscribers", count = subs),
        Some(subs) => crate::i18n::youtube(subs),
        None => String::new(),
    }
}
