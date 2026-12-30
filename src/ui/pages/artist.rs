//! GPUI artist page: banner header with the action row, the top songs list,
//! and horizontal card shelves for albums, singles, videos, playlists,
//! featured appearances and related artists.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::{h_flex, v_flex, StyledExt as _};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::CoreRef;
use crate::model::{ItemKind, LikeStatus, MediaItem, Person, Track};
use crate::net::artist::{self, ArtistData, CardSection, SongSection};
use crate::queue::QueueSource;
use crate::ui::components::{
    explicit_badge, icon, icon_button, like_color, like_icon, muted, pill_button, secondary_pill,
    section_title, spinner, status_block,
};
use crate::ui::cover::cover_art;
use crate::ui::root::{AppRoot, NavRequest};
use crate::ui::theme::AppTheme;

const BANNER_HEIGHT: f32 = 220.0;
const AVATAR_SIZE: f32 = 112.0;
const CARD_SIZE: f32 = 150.0;
const CARD_SECTION_LIMIT: usize = 10;
const DESCRIPTION_PREVIEW: usize = 280;
const INITIAL_SONGS: usize = 5;

static WIKIPEDIA_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"(?i)\s*From Wikipedia[^\n]*").expect("valid wikipedia regex"));
static SPACES_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"[^\S\n]{2,}").expect("valid spaces regex"));
static NEWLINES_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"\n{3,}").expect("valid newlines regex"));
static BANNER_CROP_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"=w\d+-h\d+-p").expect("valid banner crop regex"));

pub struct ArtistPage {
    core: CoreRef,
    root: Entity<AppRoot>,
    channel_id: RefCell<String>,
    artist_name: RefCell<String>,
    data: RefCell<Option<ArtistData>>,
    loading: Cell<bool>,
    error: RefCell<Option<String>>,
    generation: Cell<u64>,
    description_expanded: Cell<bool>,
    subscribed: Cell<bool>,
    song_limit: Cell<usize>,
    loading_more_songs: Cell<bool>,
    section_limits: RefCell<HashMap<&'static str, usize>>,
    _subs: Vec<Subscription>,
}

impl ArtistPage {
    pub fn new(
        core: CoreRef,
        root: Entity<AppRoot>,
        channel_id: Option<String>,
        name: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let resolved_id = channel_id.filter(|id| !id.is_empty());
        let initial_name = name
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| tr!("Artist Name"));
        let hub = core.hub.clone();
        let mut page = Self {
            core,
            root,
            channel_id: RefCell::new(String::new()),
            artist_name: RefCell::new(initial_name),
            data: RefCell::new(None),
            loading: Cell::new(true),
            error: RefCell::new(None),
            generation: Cell::new(0),
            description_expanded: Cell::new(false),
            subscribed: Cell::new(false),
            song_limit: Cell::new(INITIAL_SONGS),
            loading_more_songs: Cell::new(false),
            section_limits: RefCell::new(HashMap::new()),
            _subs: Vec::new(),
        };
        let subscription = cx.subscribe(&hub, |this, _hub, event: &crate::state::PlayerEvent, cx| {
            if matches!(
                event,
                crate::state::PlayerEvent::Track
                    | crate::state::PlayerEvent::Status
                    | crate::state::PlayerEvent::Queue
                    | crate::state::PlayerEvent::Modes
            ) {
                cx.notify();
            }
            let _ = this;
        });
        page._subs.push(subscription);
        match resolved_id {
            Some(id) => {
                page.channel_id.replace(id);
                page.refresh(cx);
            }
            None => page.resolve_from_player(cx),
        }
        page
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let channel_id = self.channel_id.borrow().clone();
        if channel_id.is_empty() {
            self.resolve_from_player(cx);
            return;
        }
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        self.loading.set(true);
        self.error.replace(None);
        cx.notify();
        let api = self.core.net.client().api();
        let wanted = channel_id.clone();
        let handle = self.core.net.spawn(async move { artist::get_artist(api, &wanted).await });
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation.get() != generation {
                    return;
                }
                this.loading.set(false);
                match result {
                    Ok(Ok(data)) => {
                        let name = if data.name.is_empty() {
                            tr!("Unknown Artist")
                        } else {
                            data.name.clone()
                        };
                        *this.artist_name.borrow_mut() = name;
                        let subscribed = compute_subscribed(&this.core, &channel_id, &data);
                        this.subscribed.set(subscribed);
                        if subscribed && !data.is_channel && !this.core.net.client().is_authenticated() {
                            let artist_name_snapshot = this.artist_name.borrow().clone();
                            let card = artist_card_from(&channel_id, &data, &artist_name_snapshot);
                            this.core.local.refresh_subscription(&card);
                        }
                        *this.data.borrow_mut() = Some(data);
                        this.description_expanded.set(false);
                        this.song_limit.set(INITIAL_SONGS);
                        this.loading_more_songs.set(false);
                        this.section_limits.borrow_mut().clear();
                        this.error.replace(None);
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(%err, id = %channel_id, "artist fetch failed");
                        this.error.replace(Some(err.to_string()));
                    }
                    Err(err) => {
                        this.error.replace(Some(err.to_string()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn resolve_from_player(&mut self, cx: &mut Context<Self>) {
        let video_id = self.core.player.state().video_id();
        if video_id.is_empty() {
            self.loading.set(false);
            self.error.replace(Some(tr!("Nothing is playing right now")));
            cx.notify();
            return;
        }
        self.loading.set(true);
        self.error.replace(None);
        cx.notify();
        let api = self.core.net.client().api();
        let wanted = video_id.clone();
        let handle = self.core.net.spawn(async move {
            match artist::channel_of_video(&*api, &wanted).await {
                Ok(Some((channel, author))) => Some((channel, author)),
                _ => match crate::net::playlists::get_watch_playlist(&*api, Some(&wanted), None, 1, false).await {
                    Ok(watch) => watch
                        .tracks
                        .into_iter()
                        .map(|row| row.track)
                        .find(|track| track.video_id.0 == wanted)
                        .and_then(|track| {
                            let fallback = track.artist.clone();
                            let mut found = None;
                            for person in track.artists {
                                if let Some(id) = person.id.filter(|id| !id.is_empty()) {
                                    let name = if person.name.is_empty() { fallback.clone() } else { person.name };
                                    found = Some((id, name));
                                    break;
                                }
                            }
                            found
                        }),
                    Err(_) => None,
                },
            }
        });
        cx.spawn(async move |this, cx| {
            let found = handle.await.ok().flatten();
            let _ = this.update(cx, |this, cx| match found {
                Some((id, name)) => {
                    let root = this.root.clone();
                    root.update(cx, |root, cx| root.open_artist(Some(id), name, cx));
                }
                None => {
                    this.loading.set(false);
                    this.error.replace(Some(tr!("No artist information is available for the current track")));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn toggle_subscribe(&mut self, cx: &mut Context<Self>) {
        let channel_id = self.channel_id.borrow().clone();
        if channel_id.is_empty() {
            return;
        }
        let old = self.subscribed.get();
        let new = !old;
        self.subscribed.set(new);
        cx.notify();
        if !self.core.net.client().is_authenticated() {
            let card = self.artist_card();
            self.core.local.set_subscribed(&card, new);
            if new {
                self.core.local.refresh_subscription(&card);
            }
            self.root.update(cx, |root, cx| root.refresh_library(cx));
            return;
        }
        let subscribe_id = self
            .data
            .borrow()
            .as_ref()
            .and_then(|data| data.channel_id.clone())
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| channel_id.clone());
        let api = self.core.net.client().api();
        let handle = self.core.net.spawn(async move {
            if new {
                artist::subscribe(&api, &subscribe_id).await
            } else {
                artist::unsubscribe(&api, &subscribe_id).await
            }
        });
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(())) => {
                        this.core.net.caches().set_subscribed(&channel_id, new);
                        this.root.update(cx, |root, cx| root.refresh_library(cx));
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(%err, channel_id, "failed to toggle subscription");
                        this.subscribed.set(old);
                        this.root.update(cx, |root, cx| root.toast(tr!("Couldn't update subscription"), cx));
                    }
                    Err(err) => {
                        tracing::warn!(%err, channel_id, "subscription task failed");
                        this.subscribed.set(old);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn artist_card(&self) -> MediaItem {
        let channel_id = self.channel_id.borrow().clone();
        let fallback = self.artist_name.borrow().clone();
        let data = self.data.borrow();
        match data.as_ref() {
            Some(data) => artist_card_from(&channel_id, data, &fallback),
            None => MediaItem {
                kind: ItemKind::Artist,
                id: channel_id,
                title: fallback,
                ..MediaItem::default()
            },
        }
    }

    fn toggle_like(&mut self, track: &Track, cx: &mut Context<Self>) {
        if track.video_id.0.is_empty() {
            return;
        }
        let state = self.core.player.state();
        let current = if state.video_id() == track.video_id.0 {
            LikeStatus::parse(&state.like_status())
        } else {
            track.like_status
        };
        let next = if current == LikeStatus::Like {
            LikeStatus::Indifferent
        } else {
            LikeStatus::Like
        };
        self.core.player.rate(track.video_id.clone(), next, Some(track.clone()));
        if let Some(data) = self.data.borrow_mut().as_mut() {
            if let Some(songs) = data.songs.as_mut() {
                for song in songs.results.iter_mut() {
                    if song.video_id == track.video_id {
                        song.like_status = next;
                    }
                }
            }
        }
        cx.notify();
    }

    fn queue_source(&self) -> Option<QueueSource> {
        let channel_id = self.channel_id.borrow().clone();
        let name = self.artist_name.borrow().clone();
        let id = if channel_id.is_empty() {
            format!("artist:{name}")
        } else {
            channel_id
        };
        if id.is_empty() {
            return None;
        }
        Some(QueueSource::new(id, name))
    }

    fn shelf_source(&self, shelf: &str) -> Option<QueueSource> {
        let mut source = self.queue_source()?;
        source.title = format!("{} - {}", source.title, crate::i18n::gettext(shelf));
        Some(source)
    }

    fn build_queue_tracks(&self) -> Vec<Track> {
        let data = self.data.borrow();
        let Some(songs) = data.as_ref().and_then(|data| data.songs.as_ref()) else {
            return Vec::new();
        };
        let artist_name = self.artist_name.borrow().clone();
        let channel_id = self.channel_id.borrow().clone();
        songs
            .results
            .iter()
            .map(|song| {
                let mut track = song.clone();
                if track.artists.is_empty() {
                    track.artists = vec![Person {
                        name: if artist_name.is_empty() {
                            tr!("Unknown Artist")
                        } else {
                            artist_name.clone()
                        },
                        id: (!channel_id.is_empty()).then(|| channel_id.clone()),
                    }];
                } else {
                    for person in &mut track.artists {
                        if person.name.is_empty() {
                            person.name = artist_name.clone();
                        }
                        if person.id.is_none() && person.name == artist_name {
                            person.id = (!channel_id.is_empty()).then(|| channel_id.clone());
                        }
                    }
                }
                track.artist = track
                    .artists
                    .iter()
                    .map(|person| person.name.as_str())
                    .filter(|name| !name.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ");
                if track.artist.is_empty() {
                    track.artist = artist_name.clone();
                }
                track
            })
            .collect()
    }

    fn play_top(&self, shuffle: bool) {
        let tracks = self.build_queue_tracks();
        if tracks.is_empty() {
            return;
        }
        self.core.player.play_tracks(
            tracks,
            if shuffle { usize::MAX } else { 0 },
            shuffle,
            self.queue_source(),
            false,
        );
    }

    fn play_song(&self, video_id: &str, cx: &mut Context<Self>) {
        let tracks = self.build_queue_tracks();
        if tracks.is_empty() {
            return;
        }
        let start = tracks
            .iter()
            .position(|track| track.video_id.0 == video_id)
            .unwrap_or(0);
        self.core
            .player
            .play_tracks(tracks, start, false, self.shelf_source("Top Songs"), false);
        cx.notify();
    }

    fn start_radio(&self, cx: &mut Context<Self>) {
        let (radio_id, first_song, name) = {
            let data = self.data.borrow();
            match data.as_ref() {
                Some(data) => (
                    data.radio_id.clone().filter(|id| !id.is_empty()),
                    data.songs
                        .as_ref()
                        .and_then(|songs| songs.results.first())
                        .map(|track| track.video_id.0.clone())
                        .filter(|id| !id.is_empty()),
                    if data.name.is_empty() {
                        self.artist_name.borrow().clone()
                    } else {
                        data.name.clone()
                    },
                ),
                None => (None, None, self.artist_name.borrow().clone()),
            }
        };
        let started = match (radio_id, first_song) {
            (Some(radio_id), _) => {
                self.core.player.start_radio(None, Some(radio_id), &name);
                true
            }
            (None, Some(seed)) => {
                self.core.player.start_radio(Some(seed), None, &name);
                true
            }
            (None, None) => false,
        };
        if !started {
            self.root.update(cx, |root, cx| root.toast(tr!("Radio unavailable"), cx));
        }
    }

    fn expand_section(&mut self, title: &'static str, count: usize, cx: &mut Context<Self>) {
        self.section_limits.borrow_mut().insert(title, count);
        cx.notify();
    }

    fn card_limit(&self, title: &'static str) -> usize {
        self.section_limits
            .borrow()
            .get(title)
            .copied()
            .unwrap_or(CARD_SECTION_LIMIT)
    }

    fn open_discography(
        &self,
        channel_id: String,
        title: String,
        browse_id: Option<String>,
        params: Option<String>,
        initial: Vec<MediaItem>,
        cx: &mut Context<Self>,
    ) {
        self.root.update(cx, |root, cx| {
            root.open_discography(channel_id, title, browse_id, params, initial, cx);
        });
    }

    fn load_more_songs(&mut self, cx: &mut Context<Self>) {
        let (result_len, browse_id) = {
            let data = self.data.borrow();
            match data.as_ref().and_then(|data| data.songs.as_ref()) {
                Some(section) => (section.results.len(), section.browse_id.clone()),
                None => return,
            }
        };
        let limit = self.song_limit.get();
        if result_len > limit {
            let next = if limit < 10 {
                10
            } else if limit < 25 {
                25
            } else {
                limit + 25
            };
            self.song_limit.set(next.min(result_len));
            cx.notify();
            return;
        }
        let Some(browse_id) = browse_id else {
            return;
        };
        if self.loading_more_songs.get() {
            return;
        }
        self.loading_more_songs.set(true);
        cx.notify();
        let generation = self.generation.get();
        let api = self.core.net.client().api();
        let handle = self.core.net.spawn(async move {
            crate::net::playlists::get_playlist(&api, &browse_id, None).await
        });
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |this, cx| {
                this.loading_more_songs.set(false);
                if this.generation.get() != generation {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(Ok(details)) => {
                        let mut new_limit = None;
                        if let Some(data) = this.data.borrow_mut().as_mut() {
                            if let Some(section) = data.songs.as_mut() {
                                let seen: HashSet<String> =
                                    section.results.iter().map(|track| track.video_id.0.clone()).collect();
                                let fresh: Vec<Track> = details
                                    .tracks
                                    .into_iter()
                                    .filter(|track| !track.video_id.0.is_empty() && !seen.contains(&track.video_id.0))
                                    .collect();
                                section.results.extend(fresh);
                                section.browse_id = None;
                                new_limit = Some(section.results.len());
                            }
                        }
                        if let Some(new_limit) = new_limit {
                            this.song_limit.set(new_limit);
                        }
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(%err, "load more songs failed");
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn activate_card(
        &mut self,
        item: &MediaItem,
        shelf: &'static str,
        source: Option<QueueSource>,
        cx: &mut Context<Self>,
    ) {
        let source = source.or_else(|| self.shelf_source(shelf));
        activate_item(&self.core, &self.root, item, source, cx);
    }

    fn render_content(&self, data: &ArtistData, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        let mut content = v_flex().w_full().gap(px(28.0));
        content = content.child(self.render_header(data, theme, cx));
        if let Some(songs) = data.songs.as_ref().filter(|songs| !songs.results.is_empty()) {
            content = content.child(self.render_songs_section(songs, theme, cx));
        }
        let card_sections = [
            ("Albums", &data.albums),
            ("Singles & EPs", &data.singles),
            ("Videos", &data.videos),
            ("Playlists", &data.playlists),
            ("Featured On", &data.featured_on),
            ("Fans Might Also Like", &data.related),
        ];
        for (title, section) in card_sections {
            if let Some(section) = section.as_ref().filter(|section| !section.results.is_empty()) {
                content = content.child(self.render_card_section(title, section, theme, cx));
            }
        }
        content.into_any_element()
    }

    fn render_header(&self, data: &ArtistData, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        let banner_url = data
            .banner
            .last()
            .or_else(|| data.thumbnails.last())
            .cloned()
            .unwrap_or_default();
        let banner_image: AnyElement = if banner_url.is_empty() {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.card_bg)
                .child(icon(IconName::Image, 44.0, theme.dim_fg.opacity(0.35)))
                .into_any_element()
        } else if let Some(image) = self.core.cover.image(&uncropped_banner(&banner_url), Some(1200)) {
            img(image)
                .size_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element()
        } else {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.card_bg)
                .child(icon(IconName::Image, 44.0, theme.dim_fg.opacity(0.35)))
                .into_any_element()
        };
        let banner = div()
            .w_full()
            .h(px(BANNER_HEIGHT))
            .rounded(px(16.0))
            .overflow_hidden()
            .bg(theme.card_bg)
            .child(banner_image);
        let avatar_url = data.thumbnails.last().cloned().unwrap_or_default();
        let avatar = div()
            .mt(px(-48.0))
            .rounded(px(16.0))
            .border_1()
            .border_color(theme.border.opacity(0.25))
            .bg(theme.view_bg)
            .p(px(3.0))
            .child(cover_art(
                &self.core.cover,
                &avatar_url,
                "",
                AVATAR_SIZE,
                13.0,
                theme.card_bg,
                theme.dim_fg,
            ));
        let name = if data.name.is_empty() {
            self.artist_name.borrow().clone()
        } else {
            data.name.clone()
        };
        let meta = meta_line(data);
        let title_row = h_flex()
            .items_end()
            .gap(px(16.0))
            .w_full()
            .child(avatar)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .pb(px(2.0))
                    .gap(px(2.0))
                    .child(
                        div()
                            .w_full()
                            .text_size(px(30.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.fg)
                            .truncate()
                            .child(name),
                    )
                    .when(!meta.is_empty(), |el| {
                        el.child(
                            div()
                                .w_full()
                                .text_size(px(13.0))
                                .text_color(theme.dim_fg)
                                .truncate()
                                .child(meta),
                        )
                    }),
            );
        let mut info = v_flex().w_full().gap(px(12.0)).child(title_row);
        if !data.is_channel {
            let mut actions = h_flex().flex_wrap().items_center().gap(px(8.0));
            actions = actions.child(pill_button(
                "artist-play",
                tr!("Play"),
                Some(IconName::Play),
                theme,
                cx.listener(|this, _: &ClickEvent, _, _| this.play_top(false)),
            ));
            actions = actions.child(icon_button(
                "artist-shuffle",
                IconName::Shuffle,
                18.0,
                theme.fg,
                Some("Shuffle"),
                cx.listener(|this, _: &ClickEvent, _, _| this.play_top(true)),
            ));
            let has_radio = data
                .radio_id
                .as_deref()
                .is_some_and(|id| !id.is_empty())
                || data.songs.as_ref().is_some_and(|songs| !songs.results.is_empty());
            if has_radio {
                actions = actions.child(icon_button(
                    "artist-radio",
                    IconName::Radio,
                    18.0,
                    theme.fg,
                    Some("Start Radio"),
                    cx.listener(|this, _: &ClickEvent, _, cx| this.start_radio(cx)),
                ));
            }
            let subscribed = self.subscribed.get();
            let star_color = if subscribed { theme.accent_text } else { theme.fg };
            actions = actions.child(icon_button(
                "artist-subscribe",
                IconName::Star,
                18.0,
                star_color,
                Some(if subscribed { "Unsubscribe" } else { "Subscribe" }),
                cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_subscribe(cx)),
            ));
            info = info.child(actions);
        }
        let clean = clean_description(data.description.as_deref());
        if !clean.is_empty() {
            let expanded = self.description_expanded.get();
            let long = clean.chars().count() > DESCRIPTION_PREVIEW;
            let shown = if expanded || !long {
                clean.clone()
            } else {
                preview_of(&clean)
            };
            let mut description = v_flex()
                .max_w(px(760.0))
                .gap(px(4.0))
                .child(
                    div()
                        .w_full()
                        .text_size(px(14.0))
                        .line_height(px(20.0))
                        .text_color(theme.fg.opacity(0.85))
                        .when(!expanded && long, |el| el.line_clamp(3))
                        .child(shown),
                );
            if long {
                description = description.child(
                    Button::new("artist-description-toggle")
                        .link()
                        .small()
                        .label(if expanded { tr!("Show less") } else { tr!("Read more") })
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.description_expanded.set(!this.description_expanded.get());
                            cx.notify();
                        })),
                );
            }
            info = info.child(description);
        }
        v_flex()
            .w_full()
            .gap(px(8.0))
            .child(banner)
            .child(div().w_full().px(px(16.0)).child(info))
            .into_any_element()
    }

    fn render_songs_section(
        &self,
        section: &SongSection,
        theme: &AppTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let limit = self.song_limit.get().min(section.results.len()).max(1);
        let visible = &section.results[..limit];
        let state = self.core.player.state();
        let playing_id = state.video_id();
        let player_like = state.like_status();
        let source = self.shelf_source("Top Songs");
        let channel_id = self.channel_id.borrow().clone();
        let page_title = format!(
            "{} - {}",
            self.artist_name.borrow().clone(),
            crate::i18n::gettext("Top Songs")
        );
        let browse_id = section.browse_id.clone();
        let initial_for_discography: Vec<MediaItem> = if browse_id.is_none() {
            section.results.iter().map(MediaItem::from_track).collect()
        } else {
            Vec::new()
        };
        let mut sec = v_flex().w_full().gap(px(8.0));
        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(section_title(crate::i18n::gettext("Top Songs"), theme))
            .child(secondary_pill(
                "artist-top-songs-view-all",
                Some(tr!("View All")),
                None,
                theme,
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.open_discography(
                        channel_id.clone(),
                        page_title.clone(),
                        browse_id.clone(),
                        None,
                        initial_for_discography.clone(),
                        cx,
                    );
                }),
            ));
        sec = sec.child(header);
        let mut list = v_flex().w_full().gap(px(2.0));
        for (index, track) in visible.iter().enumerate() {
            list = list.child(self.render_song_row(
                track,
                index,
                &playing_id,
                &player_like,
                source.clone(),
                theme,
                cx,
            ));
        }
        sec = sec.child(list);
        let has_more_local = section.results.len() > limit;
        let has_more_online = section.browse_id.is_some();
        if has_more_local || has_more_online {
            let loading = self.loading_more_songs.get();
            let mut footer = h_flex()
                .w_full()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .pt(px(4.0));
            if loading {
                footer = footer
                    .child(spinner(theme))
                    .child(muted(tr!("Loading..."), 13.0, theme));
            } else {
                footer = footer.child(secondary_pill(
                    "artist-top-songs-more",
                    Some(tr!("Load More")),
                    None,
                    theme,
                    cx.listener(|this, _: &ClickEvent, _, cx| this.load_more_songs(cx)),
                ));
            }
            sec = sec.child(footer);
        }
        sec.into_any_element()
    }

    fn render_song_row(
        &self,
        track: &Track,
        index: usize,
        playing_id: &str,
        player_like: &str,
        source: Option<QueueSource>,
        theme: &AppTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let video_id = track.video_id.0.clone();
        let is_playing = !video_id.is_empty() && playing_id == video_id;
        let track_like = if is_playing {
            LikeStatus::parse(player_like)
        } else {
            track.like_status
        };
        let artist_name_snapshot = self.artist_name.borrow().clone();
        let subtitle = song_subtitle(track, &artist_name_snapshot);
        let title_color = if is_playing { theme.playing_fg } else { theme.fg };
        let indicator: AnyElement = if is_playing {
            div()
                .w(px(20.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(icon(IconName::AudioLines, 16.0, theme.accent_text))
                .into_any_element()
        } else {
            div()
                .w(px(20.0))
                .flex_none()
                .text_size(px(12.0))
                .text_color(theme.dim_fg)
                .child(format!("{}", index + 1))
                .into_any_element()
        };
        let cover = cover_art(
            &self.core.cover,
            track.thumb.as_deref().unwrap_or(""),
            &video_id,
            44.0,
            6.0,
            theme.card_bg,
            theme.dim_fg,
        );
        let title_row = h_flex()
            .w_full()
            .gap(px(6.0))
            .min_w_0()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(14.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(title_color)
                    .child(track.title.clone()),
            )
            .when(track.is_explicit, |el| el.child(explicit_badge(theme)));
        let texts = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(2.0))
            .child(title_row)
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(theme.dim_fg)
                    .child(subtitle),
            );
        let duration = div()
            .w(px(44.0))
            .flex_none()
            .text_right()
            .text_size(px(12.0))
            .text_color(theme.dim_fg)
            .child(crate::ui::format_track_time(track.duration_seconds));
        let like_track = track.clone();
        let like_button = icon_button(
            format!("artist-like-{index}-{video_id}"),
            like_icon(track_like),
            16.0,
            like_color(track_like, theme),
            None,
            cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_like(&like_track, cx)),
        );
        let menu_core = self.core.clone();
        let menu_root = self.root.clone();
        let menu_track = track.clone();
        let menu_source = source.clone();
        let more_button = icon_button(
            format!("artist-more-{index}-{video_id}"),
            IconName::EllipsisVertical,
            16.0,
            theme.dim_fg,
            Some("More"),
            |_: &ClickEvent, _: &mut Window, _: &mut gpui_kit::App| {},
        )
        .dropdown_menu(move |menu, _window, _cx| {
            song_menu(
                menu,
                menu_core.clone(),
                menu_root.clone(),
                menu_track.clone(),
                menu_source.clone(),
            )
        });
        let context_core = self.core.clone();
        let context_root = self.root.clone();
        let context_track = track.clone();
        let context_source = source;
        let click_video = video_id.clone();
        let hover = theme.hover;
        let mut row = div()
            .id(format!("artist-song-{index}-{video_id}"))
            .w_full()
            .rounded(px(8.0))
            .px(px(8.0))
            .py(px(6.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .cursor_pointer()
            .child(indicator)
            .child(cover)
            .child(texts)
            .child(duration)
            .child(like_button)
            .child(more_button);
        if is_playing {
            row = row.bg(theme.playing_bg);
        } else {
            row = row.hover(move |style| style.bg(hover));
        }
        row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.play_song(&click_video, cx)))
            .context_menu(move |menu, _window, _cx| {
                song_menu(
                    menu,
                    context_core.clone(),
                    context_root.clone(),
                    context_track.clone(),
                    context_source.clone(),
                )
            })
            .into_any_element()
    }

    fn render_card_section(
        &self,
        title: &'static str,
        section: &CardSection,
        theme: &AppTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let limit = self.card_limit(title).min(section.results.len()).max(1);
        let visible = &section.results[..limit];
        let can_view_all =
            section.results.len() > limit || section.browse_id.is_some() || section.params.is_some();
        let mut sec = v_flex().w_full().gap(px(10.0));
        let mut header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(section_title(crate::i18n::gettext(title), theme));
        if can_view_all {
            let channel_id = self.channel_id.borrow().clone();
            let page_title = format!(
                "{} - {}",
                self.artist_name.borrow().clone(),
                crate::i18n::gettext(title)
            );
            let browse_id = section.browse_id.clone();
            let params = section.params.clone();
            let total = section.results.len();
            let has_browse = browse_id.is_some() || params.is_some();
            header = header.child(secondary_pill(
                format!("artist-view-all-{title}"),
                Some(tr!("View All")),
                None,
                theme,
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if has_browse {
                        this.open_discography(
                            channel_id.clone(),
                            page_title.clone(),
                            browse_id.clone(),
                            params.clone(),
                            Vec::new(),
                            cx,
                        );
                    } else {
                        this.expand_section(title, total, cx);
                    }
                }),
            ));
        }
        sec = sec.child(header);
        let source = self.shelf_source(title);
        let mut strip = div()
            .id(format!("shelf:{title}"))
            .w_full()
            .overflow_x_scroll()
            .flex()
            .flex_row()
            .gap(px(12.0))
            .pb(px(4.0));
        for (index, item) in visible.iter().enumerate() {
            strip = strip.child(self.render_card(item, title, index, source.clone(), theme, cx));
        }
        sec = sec.child(strip);
        sec.into_any_element()
    }

    fn render_card(
        &self,
        item: &MediaItem,
        shelf: &'static str,
        index: usize,
        source: Option<QueueSource>,
        theme: &AppTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = item.shown_title();
        let detail = item.detail();
        let cover = cover_art(
            &self.core.cover,
            item.thumb.as_deref().unwrap_or(""),
            &item.id,
            CARD_SIZE,
            8.0,
            theme.card_bg,
            theme.dim_fg,
        );
        let click_item = item.clone();
        let click_source = source.clone();
        let menu_item = item.clone();
        let menu_source = source;
        let menu_core = self.core.clone();
        let menu_root = self.root.clone();
        let hover = theme.hover;
        let card = div()
            .id(format!("artist-card-{shelf}-{index}-{}", item.id))
            .w(px(CARD_SIZE))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(4.0))
            .rounded(px(10.0))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.activate_card(&click_item, shelf, click_source.clone(), cx)
            }))
            .child(cover)
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg)
                    .child(title),
            )
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(theme.dim_fg)
                    .child(detail),
            );
        card.context_menu(move |menu, _window, _cx| {
            item_menu(
                menu,
                menu_core.clone(),
                menu_root.clone(),
                menu_item.clone(),
                menu_source.clone(),
            )
        })
        .into_any_element()
    }
}

impl Render for ArtistPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = crate::ui::theme::theme_for(cx);
        let maybe_data = self.data.borrow().clone();
        let body: AnyElement = if let Some(data) = maybe_data {
            self.render_content(&data, &theme, cx)
        } else if self.loading.get() {
            div()
                .w_full()
                .h(px(360.0))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    v_flex()
                        .items_center()
                        .gap(px(12.0))
                        .child(spinner(&theme))
                        .child(muted(tr!("Loading artist…"), 13.0, &theme)),
                )
                .into_any_element()
        } else {
            let message = self
                .error
                .borrow()
                .clone()
                .unwrap_or_else(|| tr!("Artist unavailable"));
            let retry = pill_button(
                "artist-retry",
                tr!("Retry"),
                Some(IconName::RefreshCw),
                &theme,
                cx.listener(|this, _: &ClickEvent, _, cx| this.refresh(cx)),
            )
            .into_any_element();
            div()
                .w_full()
                .py(px(48.0))
                .child(status_block(
                    IconName::TriangleAlert,
                    tr!("Couldn't load artist"),
                    message,
                    &theme,
                    Some(retry),
                ))
                .into_any_element()
        };
        div()
            .id("artist-scroll")
            .size_full()
            .overflow_y_scroll()
            .bg(theme.view_bg)
            .child(
                div()
                    .w_full()
                    .max_w(px(1024.0))
                    .mx_auto()
                    .px(px(24.0))
                    .pb(px(36.0))
                    .pt(px(12.0))
                    .child(body),
            )
    }
}

fn compute_subscribed(core: &CoreRef, channel_id: &str, data: &ArtistData) -> bool {
    if core.net.client().is_authenticated() {
        data.subscribed || (!channel_id.is_empty() && core.net.caches().is_subscribed(channel_id))
    } else {
        !channel_id.is_empty() && core.local.is_subscribed(channel_id)
    }
}

fn artist_card_from(channel_id: &str, data: &ArtistData, fallback_name: &str) -> MediaItem {
    MediaItem {
        kind: ItemKind::Artist,
        id: channel_id.to_owned(),
        title: if data.name.is_empty() {
            fallback_name.to_owned()
        } else {
            data.name.clone()
        },
        thumb: data.thumbnails.last().cloned(),
        subscribers: data.subscribers.clone().filter(|subs| !subs.is_empty()),
        ..MediaItem::default()
    }
}

fn meta_line(data: &ArtistData) -> String {
    let mut parts = Vec::new();
    if let Some(subs) = data.subscribers.as_deref().map(str::trim).filter(|subs| !subs.is_empty()) {
        parts.push(tr!("{count} subscribers", count = subs));
    }
    if let Some(views) = data.views.as_deref().map(str::trim).filter(|views| !views.is_empty()) {
        parts.push(crate::i18n::youtube(views));
    }
    parts.join(" • ")
}

fn clean_description(description: Option<&str>) -> String {
    let Some(description) = description.filter(|text| !text.is_empty()) else {
        return String::new();
    };
    let clean = WIKIPEDIA_RE.replace_all(description, "").trim().to_owned();
    let clean = SPACES_RE.replace_all(&clean, " ").into_owned();
    NEWLINES_RE.replace_all(&clean, "\n\n").into_owned()
}

fn preview_of(text: &str) -> String {
    let head: String = text.chars().take(DESCRIPTION_PREVIEW).collect();
    match head.rfind(' ') {
        Some(index) => format!("{}…", &head[..index]),
        None => format!("{head}…"),
    }
}

fn uncropped_banner(url: &str) -> String {
    BANNER_CROP_RE.replace(url, "=w1920").into_owned()
}

fn song_subtitle(track: &Track, artist_name: &str) -> String {
    let mut album_name = track
        .album
        .as_ref()
        .map(|album| album.name.clone())
        .unwrap_or_default();
    if album_name == track.title {
        album_name = tr!("Single");
    }
    let mut subtitle = track.artist.clone();
    if subtitle.is_empty() {
        subtitle = track
            .artists
            .iter()
            .map(|person| person.name.as_str())
            .filter(|name| !name.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
    }
    if subtitle.is_empty() {
        subtitle = artist_name.to_owned();
    }
    if !album_name.is_empty() {
        if subtitle.is_empty() {
            subtitle = album_name;
        } else {
            subtitle = format!("{subtitle} • {album_name}");
        }
    }
    subtitle
}

/// Shared click handler for artist and discography cards.
pub(crate) fn activate_item<C: AppContext>(
    core: &CoreRef,
    root: &Entity<AppRoot>,
    item: &MediaItem,
    source: Option<QueueSource>,
    cx: &mut C,
) {
    match item.kind {
        ItemKind::Song | ItemKind::Video => {
            if let Some(track) = item.to_track() {
                core.player.play_tracks(vec![track], 0, false, source, false);
            }
        }
        ItemKind::Album => {
            let id = if item.id.is_empty() {
                item.playlist_id.clone().unwrap_or_default()
            } else {
                item.id.clone()
            };
            if !id.is_empty() {
                let title = item.title.clone();
                let thumb = item.thumb.clone();
                root.update(cx, |root, cx| {
                    root.navigate(
                        NavRequest::Album {
                            id,
                            title,
                            thumb,
                        },
                        cx,
                    );
                });
            }
        }
        ItemKind::Playlist => {
            if !item.id.is_empty() {
                let id = item.id.clone();
                let title = item.title.clone();
                let thumb = item.thumb.clone();
                root.update(cx, |root, cx| {
                    root.navigate(NavRequest::Playlist { id, title, thumb }, cx);
                });
            }
        }
        ItemKind::Artist => {
            let id = item.id.clone();
            let name = item.title.clone();
            root.update(cx, |root, cx| root.open_artist(Some(id), name, cx));
        }
    }
}

/// Build the song context menu. Used by song rows, playable cards and the
/// discography page.
pub(crate) fn song_menu(
    mut menu: PopupMenu,
    core: CoreRef,
    root: Entity<AppRoot>,
    track: Track,
    source: Option<QueueSource>,
) -> PopupMenu {
    let video_id = track.video_id.0.clone();
    if !video_id.is_empty() {
        let play_core = core.clone();
        let play_track = track.clone();
        let play_source = source.clone();
        menu = menu.item(
            PopupMenuItem::new(tr!("Play"))
                .icon(IconName::Play)
                .on_click(move |_, _, _| {
                    play_core.player.play_tracks(
                        vec![play_track.clone()],
                        0,
                        false,
                        play_source.clone(),
                        false,
                    );
                }),
        );
        let next_core = core.clone();
        let next_root = root.clone();
        let next_track = track.clone();
        menu = menu.item(
            PopupMenuItem::new(tr!("Play Next"))
                .icon(IconName::ListEnd)
                .on_click(move |_, _, cx| {
                    next_core.player.add_to_queue(vec![next_track.clone()], true);
                    let _ = next_root.update(cx, |root, cx| root.toast(tr!("Playing next"), cx));
                }),
        );
        let queue_core = core.clone();
        let queue_root = root.clone();
        let queue_track = track.clone();
        menu = menu.item(
            PopupMenuItem::new(tr!("Add to Queue"))
                .icon(IconName::ListPlus)
                .on_click(move |_, _, cx| {
                    queue_core.player.add_to_queue(vec![queue_track.clone()], false);
                    let _ = queue_root.update(cx, |root, cx| root.toast(tr!("Added to queue"), cx));
                }),
        );
    }
    if let Some(person) = track
        .artists
        .iter()
        .find(|person| person.id.as_deref().is_some_and(|id| !id.is_empty()))
        .cloned()
    {
        let id = person.id.unwrap_or_default();
        let name = if person.name.is_empty() {
            track.artist.clone()
        } else {
            person.name.clone()
        };
        if !id.is_empty() {
            let go_root = root.clone();
            menu = menu.item(
                PopupMenuItem::new(tr!("Go to Artist"))
                    .icon(IconName::User)
                    .on_click(move |_, _, cx| {
                        let id = id.clone();
                        let name = name.clone();
                        let _ = go_root.update(cx, |root, cx| root.open_artist(Some(id), name, cx));
                    }),
            );
        }
    }
    if let Some(album) = track.album.as_ref() {
        if let Some(id) = album.id.clone().filter(|id| !id.is_empty()) {
            let album_title = album.name.clone();
            let go_root = root.clone();
            menu = menu.item(
                PopupMenuItem::new(tr!("Go to Album"))
                    .icon(IconName::Disc3)
                    .on_click(move |_, _, cx| {
                        let id = id.clone();
                        let title = album_title.clone();
                        let _ = go_root.update(cx, |root, cx| {
                            root.navigate(
                                NavRequest::Album {
                                    id,
                                    title,
                                    thumb: None,
                                },
                                cx,
                            );
                        });
                    }),
            );
        }
    }
    if !video_id.is_empty() {
        let radio_core = core.clone();
        let radio_root = root.clone();
        let seed = video_id.clone();
        let title = track.title.clone();
        menu = menu.item(
            PopupMenuItem::new(tr!("Start Radio"))
                .icon(IconName::Radio)
                .on_click(move |_, _, cx| {
                    radio_core.player.start_radio(Some(seed.clone()), None, &title);
                    let _ = radio_root.update(cx, |root, cx| root.toast(tr!("Starting radio..."), cx));
                }),
        );
    }
    {
        let add_core = core.clone();
        let add_root = root.clone();
        let add_track = track.clone();
        menu = menu.item(
            PopupMenuItem::new(tr!("Add to Playlist…"))
                .icon(IconName::ListPlus)
                .on_click(move |_, window, cx| {
                    crate::ui::playlist_dialogs::open_add_to_playlist(
                        add_core.clone(),
                        add_root.clone(),
                        vec![add_track.clone()],
                        window,
                        cx,
                    );
                }),
        );
    }
    if !video_id.is_empty() {
        let downloaded = core.downloads.is_downloaded(&video_id);
        let download_core = core.clone();
        let download_root = root.clone();
        let download_track = track.clone();
        let label = if downloaded {
            tr!("Remove Download")
        } else {
            tr!("Download")
        };
        let icon_name = if downloaded { IconName::Trash } else { IconName::Download };
        menu = menu.item(
            PopupMenuItem::new(label)
                .icon(icon_name)
                .on_click(move |_, _, cx| {
                    if downloaded {
                        let id = download_track.video_id.0.clone();
                        download_core.downloads.delete(&id);
                        let _ = download_root.update(cx, |root, cx| root.toast(tr!("Download removed"), cx));
                    } else {
                        download_song(&download_core, &download_root, &download_track, cx);
                    }
                }),
        );
    }
    if !video_id.is_empty() {
        let copy_root = root.clone();
        let id = video_id.clone();
        menu = menu.separator().item(
            PopupMenuItem::new(tr!("Copy Link"))
                .icon(IconName::Link)
                .on_click(move |_, _, cx| {
                    let url = format!(
                        "https://music.youtube.com/watch?v={}",
                        crate::net::twins::preferred_id(&id)
                    );
                    cx.write_to_clipboard(ClipboardItem::new_string(url));
                    let _ = copy_root.update(cx, |root, cx| root.toast(tr!("Link copied"), cx));
                }),
        );
    }
    menu
}

/// Build a media item context menu (playable items delegate to the song menu,
/// collections get collection actions).
pub(crate) fn item_menu(
    menu: PopupMenu,
    core: CoreRef,
    root: Entity<AppRoot>,
    item: MediaItem,
    source: Option<QueueSource>,
) -> PopupMenu {
    if item.kind.is_playable() {
        if let Some(track) = item.to_track() {
            return song_menu(menu, core, root, track, source);
        }
    }
    let mut menu = menu;
    let is_artist = item.kind == ItemKind::Artist;
    let collection = !is_artist && (!item.id.is_empty() || item.playlist_id.is_some());
    if collection {
        let play_core = core.clone();
        let play_root = root.clone();
        let play_item = item.clone();
        menu = menu.item(
            PopupMenuItem::new(tr!("Play"))
                .icon(IconName::Play)
                .on_click(move |_, _, cx| {
                    load_collection(&play_core, &play_root, &play_item, CollectionMode::Play, cx);
                }),
        );
        let next_core = core.clone();
        let next_root = root.clone();
        let next_item = item.clone();
        menu = menu.item(
            PopupMenuItem::new(tr!("Play Next"))
                .icon(IconName::ListEnd)
                .on_click(move |_, _, cx| {
                    load_collection(&next_core, &next_root, &next_item, CollectionMode::Next, cx);
                }),
        );
        let queue_core = core.clone();
        let queue_root = root.clone();
        let queue_item = item.clone();
        menu = menu.item(
            PopupMenuItem::new(tr!("Add to Queue"))
                .icon(IconName::ListPlus)
                .on_click(move |_, _, cx| {
                    load_collection(&queue_core, &queue_root, &queue_item, CollectionMode::Queue, cx);
                }),
        );
    }
    let nav_label = match item.kind {
        ItemKind::Album => tr!("Open Album"),
        ItemKind::Playlist => tr!("Open Playlist"),
        _ => tr!("Go to Artist"),
    };
    let nav_icon = match item.kind {
        ItemKind::Album => IconName::Disc3,
        ItemKind::Playlist => IconName::ListMusic,
        _ => IconName::User,
    };
    let nav_root = root.clone();
    let nav_item = item.clone();
    menu = menu.item(
        PopupMenuItem::new(nav_label)
            .icon(nav_icon)
            .on_click(move |_, _, cx| navigate_item(&nav_root, &nav_item, cx)),
    );
    if !is_artist {
        if let Some(person) = item
            .artists
            .iter()
            .find(|person| person.id.as_deref().is_some_and(|id| !id.is_empty()))
            .cloned()
        {
            let id = person.id.unwrap_or_default();
            let name = if person.name.is_empty() {
                item.title.clone()
            } else {
                person.name
            };
            if !id.is_empty() {
                let go_root = root.clone();
                menu = menu.item(
                    PopupMenuItem::new(tr!("Go to Artist"))
                        .icon(IconName::User)
                        .on_click(move |_, _, cx| {
                            let id = id.clone();
                            let name = name.clone();
                            let _ = go_root.update(cx, |root, cx| root.open_artist(Some(id), name, cx));
                        }),
                );
            }
        }
    }
    if !item.id.is_empty() && core.online.is_online() {
        let radio_core = core.clone();
        let radio_root = root.clone();
        let radio_item = item.clone();
        menu = menu.item(
            PopupMenuItem::new(tr!("Start Radio"))
                .icon(IconName::Radio)
                .on_click(move |_, _, cx| {
                    start_item_radio(&radio_core, &radio_root, &radio_item, cx);
                }),
        );
    }
    if collection {
        let download_core = core.clone();
        let download_root = root.clone();
        let download_item = item.clone();
        menu = menu.item(
            PopupMenuItem::new(tr!("Download"))
                .icon(IconName::Download)
                .on_click(move |_, _, cx| {
                    download_collection(&download_core, &download_root, &download_item, cx);
                }),
        );
    }
    if !item.id.is_empty() {
        let url = item_link(&item);
        let copy_root = root.clone();
        menu = menu.separator().item(
            PopupMenuItem::new(tr!("Copy Link"))
                .icon(IconName::Link)
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                    let _ = copy_root.update(cx, |root, cx| root.toast(tr!("Link copied"), cx));
                }),
        );
    }
    menu
}

fn navigate_item(root: &Entity<AppRoot>, item: &MediaItem, cx: &mut App) {
    match item.kind {
        ItemKind::Album => {
            let id = if item.id.is_empty() {
                item.playlist_id.clone().unwrap_or_default()
            } else {
                item.id.clone()
            };
            if !id.is_empty() {
                let title = item.title.clone();
                let thumb = item.thumb.clone();
                let _ = root.update(cx, |root, cx| {
                    root.navigate(NavRequest::Album { id, title, thumb }, cx);
                });
            }
        }
        ItemKind::Playlist => {
            if !item.id.is_empty() {
                let id = item.id.clone();
                let title = item.title.clone();
                let thumb = item.thumb.clone();
                let _ = root.update(cx, |root, cx| {
                    root.navigate(NavRequest::Playlist { id, title, thumb }, cx);
                });
            }
        }
        ItemKind::Artist => {
            let id = item.id.clone();
            let name = item.title.clone();
            let _ = root.update(cx, |root, cx| root.open_artist(Some(id), name, cx));
        }
        _ => {}
    }
}

fn item_link(item: &MediaItem) -> String {
    match item.kind {
        ItemKind::Playlist => format!("https://music.youtube.com/playlist?list={}", item.id),
        ItemKind::Album => format!("https://music.youtube.com/browse/{}", item.id),
        ItemKind::Artist => format!("https://music.youtube.com/channel/{}", item.id),
        _ => format!(
            "https://music.youtube.com/watch?v={}",
            crate::net::twins::preferred_id(&item.id)
        ),
    }
}

#[derive(Clone, Copy)]
enum CollectionMode {
    Play,
    Next,
    Queue,
}

fn collection_id(item: &MediaItem) -> String {
    if item.id.is_empty() {
        item.playlist_id
            .clone()
            .unwrap_or_else(|| item.title.clone())
    } else {
        item.id.clone()
    }
}

async fn collection_tracks(
    api: &dyn crate::net::browse::Browse,
    item: &MediaItem,
) -> (Vec<Track>, Option<String>) {
    let fetched = if item.kind == ItemKind::Album && item.id.starts_with("MPRE") {
        crate::net::playlists::get_album(api, &item.id).await
    } else {
        let playlist_id = item
            .playlist_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .unwrap_or(item.id.as_str());
        crate::net::playlists::get_playlist(api, playlist_id, None).await
    };
    match fetched {
        Ok(mut details) => {
            if item.kind == ItemKind::Album {
                let cover = details
                    .thumbnails
                    .last()
                    .cloned()
                    .or_else(|| item.thumb.clone());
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

fn load_collection(
    core: &CoreRef,
    root: &Entity<AppRoot>,
    item: &MediaItem,
    mode: CollectionMode,
    cx: &mut App,
) {
    let source = QueueSource::new(collection_id(item), item.title.clone());
    if item.kind == ItemKind::Playlist && crate::local_library::is_local(&item.id) {
        if let Some(details) = core.local.details(&item.id) {
            queue_collection(core, root, details.tracks, source, mode, cx);
            return;
        }
    }
    let core = core.clone();
    let root = root.clone();
    let wanted = item.clone();
    let api = core.net.client().api();
    let handle = core
        .net
        .spawn(async move { collection_tracks(&*api, &wanted).await });
    cx.spawn(async move |cx| {
        let (tracks, _) = handle.await.unwrap_or_else(|_| (Vec::new(), None));
        cx.update(|cx| {
            queue_collection(&core, &root, tracks, source, mode, cx);
        });
    })
    .detach();
}

fn queue_collection(
    core: &CoreRef,
    root: &Entity<AppRoot>,
    tracks: Vec<Track>,
    source: QueueSource,
    mode: CollectionMode,
    cx: &mut App,
) {
    let tracks: Vec<Track> = tracks
        .into_iter()
        .filter(|track| !track.video_id.0.is_empty() && track.is_available)
        .collect();
    if tracks.is_empty() {
        let _ = root.update(cx, |root, cx| root.toast(tr!("Nothing to play"), cx));
        return;
    }
    let count = tracks.len();
    match mode {
        CollectionMode::Play => {
            core.player.play_tracks(tracks, 0, false, Some(source), false);
        }
        CollectionMode::Next => {
            core.player.add_to_queue(tracks, true);
            let message = trn!("Playing {n} track next", "Playing {n} tracks next", count);
            let _ = root.update(cx, |root, cx| root.toast(message, cx));
        }
        CollectionMode::Queue => {
            core.player.add_to_queue(tracks, false);
            let message = trn!("Added {n} track to queue", "Added {n} tracks to queue", count);
            let _ = root.update(cx, |root, cx| root.toast(message, cx));
        }
    }
}

fn radio_playlist_id(playlist_id: &str) -> String {
    if playlist_id.starts_with("RD") {
        playlist_id.to_owned()
    } else {
        format!("RDAMPL{playlist_id}")
    }
}

fn start_item_radio(core: &CoreRef, root: &Entity<AppRoot>, item: &MediaItem, cx: &mut App) {
    if item.kind == ItemKind::Artist {
        let core = core.clone();
        let root = root.clone();
        let wanted = item.id.clone();
        let api = core.net.client().api();
        let handle = core
            .net
            .spawn(async move { artist::get_artist(api, &wanted).await });
        cx.spawn(async move |cx| {
            let outcome = handle.await;
            cx.update(|cx| match outcome {
                Ok(Ok(artist)) => {
                    let top_song = artist
                        .songs
                        .as_ref()
                        .and_then(|songs| songs.results.first())
                        .map(|track| track.video_id.0.clone())
                        .filter(|id| !id.is_empty());
                    match (artist.radio_id.filter(|id| !id.is_empty()), top_song) {
                        (Some(radio_id), _) => {
                            core.player.start_radio(None, Some(radio_id), &artist.name);
                        }
                        (None, Some(seed)) => {
                            core.player.start_radio(Some(seed), None, &artist.name);
                        }
                        (None, None) => {
                            let _ = root.update(cx, |root, cx| root.toast(tr!("Radio unavailable"), cx));
                        }
                    }
                }
                _ => {
                    let _ = root.update(cx, |root, cx| root.toast(tr!("Radio unavailable"), cx));
                }
            });
        })
        .detach();
        return;
    }
    let known = item
        .playlist_id
        .clone()
        .or_else(|| {
            (!item.id.starts_with("MPRE"))
                .then(|| item.id.trim_start_matches("VL").to_owned())
        })
        .filter(|id| !id.is_empty());
    if let Some(playlist_id) = known {
        core.player
            .start_radio(None, Some(radio_playlist_id(&playlist_id)), &item.title);
        let _ = root.update(cx, |root, cx| root.toast(tr!("Starting radio..."), cx));
        return;
    }
    let core = core.clone();
    let root = root.clone();
    let wanted = item.clone();
    let title = item.title.clone();
    let api = core.net.client().api();
    let handle = core
        .net
        .spawn(async move { collection_tracks(&*api, &wanted).await.1 });
    cx.spawn(async move |cx| {
        let playlist_id = handle.await.ok().flatten();
        cx.update(|cx| match playlist_id {
            Some(playlist_id) => {
                core.player
                    .start_radio(None, Some(radio_playlist_id(&playlist_id)), &title);
                let _ = root.update(cx, |root, cx| root.toast(tr!("Starting radio..."), cx));
            }
            None => {
                let _ = root.update(cx, |root, cx| root.toast(tr!("Radio unavailable"), cx));
            }
        });
    })
    .detach();
}

fn download_song(core: &CoreRef, root: &Entity<AppRoot>, track: &Track, cx: &mut App) {
    if track.video_id.0.is_empty() || track.is_live {
        return;
    }
    if core.downloads.is_downloaded(&track.video_id.0) {
        return;
    }
    if !core.online.is_online() {
        let _ = root.update(cx, |root, cx| {
            root.toast(tr!("Downloads need an internet connection"), cx)
        });
        return;
    }
    let album_title = track
        .album
        .as_ref()
        .map(|album| album.name.clone())
        .unwrap_or_default();
    let album_id = track
        .album
        .as_ref()
        .and_then(|album| album.id.clone())
        .unwrap_or_default();
    core.downloads.queue_tracks(vec![track.clone()], &album_title, &album_id);
    let _ = root.update(cx, |root, cx| root.toast(tr!("Download started"), cx));
}

fn download_collection(core: &CoreRef, root: &Entity<AppRoot>, item: &MediaItem, cx: &mut App) {
    if !core.online.is_online() {
        let _ = root.update(cx, |root, cx| {
            root.toast(tr!("Downloads need an internet connection"), cx)
        });
        return;
    }
    let core = core.clone();
    let root = root.clone();
    let wanted = item.clone();
    let api = core.net.client().api();
    let handle = core
        .net
        .spawn(async move { collection_tracks(&*api, &wanted).await.0 });
    cx.spawn(async move |cx| {
        let tracks = handle.await.unwrap_or_default();
        cx.update(|cx| {
            let pending: Vec<Track> = tracks
                .into_iter()
                .filter(|track| {
                    !track.video_id.0.is_empty()
                        && !core.downloads.is_downloaded(&track.video_id.0)
                })
                .collect();
            if pending.is_empty() {
                let _ = root.update(cx, |root, cx| root.toast(tr!("Nothing to download"), cx));
            } else {
                let count = pending.len();
                core.downloads.queue_tracks(pending, "", "");
                let message = trn!("Downloading {n} track", "Downloading {n} tracks", count);
                let _ = root.update(cx, |root, cx| root.toast(message, cx));
            }
        });
    })
    .detach();
}
