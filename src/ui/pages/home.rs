//! Home tab: the quick-picks dial, boxed song shelves and horizontal card
//! strips, with loading, offline and retry states.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::CoreRef;
use crate::model::{ItemKind, LikeStatus, MediaItem, Track, VideoId};
use crate::net::browse::Browse;
use crate::net::home::{self, HomeSection};
use crate::net::local_feed;
use crate::queue::QueueSource;
use crate::state::PlayerEvent;
use crate::ui::components::{
    explicit_badge, icon, like_color, like_icon, muted, pill_button, spinner, status_block,
};
use crate::ui::cover::cover_art;
use crate::ui::root::AppRoot;
use crate::ui::theme::{theme_for, AppTheme};

const FEED_SECTIONS: usize = 25;
const RADIO_PREF: &str = "radio_from_songs";

#[derive(Clone, Copy, PartialEq, Eq)]
enum HomeError {
    Offline,
    Empty,
    Failed,
}

pub struct HomePage {
    core: CoreRef,
    root: Entity<AppRoot>,
    dial: Vec<MediaItem>,
    shelves: Vec<HomeSection>,
    loading: bool,
    loaded: bool,
    error: Option<HomeError>,
    retry_count: u32,
    generation: u64,
    _subs: Vec<Subscription>,
}

impl HomePage {
    pub fn new(core: CoreRef, root: Entity<AppRoot>, cx: &mut Context<Self>) -> Self {
        let hub = core.hub.clone();
        let sub = cx.subscribe(&hub, |this: &mut Self, _hub, event: &PlayerEvent, cx| match event {
            PlayerEvent::Track | PlayerEvent::Queue | PlayerEvent::Status | PlayerEvent::QueueStarted => cx.notify(),
            _ => {}
        });
        let mut page = Self {
            core,
            root,
            dial: Vec::new(),
            shelves: Vec::new(),
            loading: false,
            loaded: false,
            error: None,
            retry_count: 0,
            generation: 0,
            _subs: vec![sub],
        };
        page.refresh(cx);
        page
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let my_gen = self.generation;
        self.loading = true;
        self.loaded = false;
        self.error = None;
        self.dial.clear();
        self.shelves.clear();
        cx.notify();

        if !self.core.online.is_online() {
            self.loading = false;
            self.error = Some(HomeError::Offline);
            cx.notify();
            return;
        }

        let api = self.core.net.client().api();
        let labels = self.core.net.client().localized_api().map(|api| api as Arc<dyn Browse>);
        let signals = if self.core.net.client().is_authenticated() {
            local_feed::Signals::default()
        } else {
            local_feed::Signals::read(&self.core.local)
        };
        let handle = self.core.net.spawn(async move {
            if signals.is_empty() {
                let mut sections = home::get_localized_home(api.clone(), labels, FEED_SECTIONS).await?;
                if let Some(seeds) = local_feed::quick_pick_seeds(&sections).filter(|seeds| !seeds.is_empty()) {
                    if let Some(picks) = local_feed::quick_picks(api, seeds).await {
                        sections.insert(0, picks);
                    }
                }
                return Ok::<_, crate::net::ytmusic::NetError>(sections);
            }
            let (remote, local) = tokio::join!(
                home::get_localized_home(api.clone(), labels, FEED_SECTIONS),
                local_feed::build(api, signals)
            );
            match remote {
                Ok(remote) => Ok(local_feed::merge(local, remote)),
                Err(err) if !local.is_empty() => {
                    tracing::warn!(%err, "home fetch failed, showing the local shelves");
                    Ok(local)
                }
                Err(err) => Err(err),
            }
        });

        cx.spawn(async move |this, cx| {
            let outcome = handle.await;
            let retry = this
                .update(cx, |this, cx| {
                    if this.generation != my_gen {
                        return None;
                    }
                    this.loading = false;
                    match outcome {
                        Ok(Ok(sections)) if !sections.is_empty() => {
                            this.retry_count = 0;
                            this.loaded = true;
                            this.error = None;
                            let (dial, ordered) = home::arrange(sections);
                            this.dial = dial;
                            this.shelves = ordered;
                            cx.notify();
                            None
                        }
                        Ok(Ok(_)) => {
                            this.error = Some(HomeError::Empty);
                            cx.notify();
                            None
                        }
                        Ok(Err(err)) => {
                            tracing::warn!(%err, "home fetch failed");
                            if this.retry_count < 2 {
                                this.retry_count += 1;
                                this.loading = true;
                                cx.notify();
                                Some(this.retry_count)
                            } else {
                                this.error = Some(HomeError::Failed);
                                cx.notify();
                                None
                            }
                        }
                        Err(_) => {
                            this.error = Some(HomeError::Failed);
                            cx.notify();
                            None
                        }
                    }
                })
                .ok()
                .flatten();
            if let Some(attempt) = retry {
                let timer = cx.background_executor().timer(Duration::from_millis(1500 * attempt as u64));
                timer.await;
                let _ = this.update(cx, |this, cx| {
                    this.refresh(cx);
                });
            }
        })
        .detach();
    }

    fn status_action(&self, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        pill_button(
            "home-retry",
            tr!("Retry"),
            Some(IconName::RefreshCw),
            theme,
            cx.listener(|this, _: &ClickEvent, _window, cx| {
                this.retry_count = 0;
                this.refresh(cx);
            }),
        )
        .into_any_element()
    }

    fn render_feed(&self, compact: bool, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        let gap = if compact { 20.0 } else { 28.0 };
        let side = if compact { 6.0 } else { 12.0 };
        let mut content = div()
            .w_full()
            .max_w(px(1024.0))
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(gap))
            .px(px(side))
            .py(px(24.0));

        if !self.dial.is_empty() {
            let shown = tr!("Quick picks");
            let header = self.section_header("Quick picks", &shown, None, None, theme, cx);
            let cols = if compact { 4 } else { 3 };
            let grid = self.speed_dial_grid(local_feed::QUICK_PICKS_TITLE, &self.dial, cols, compact, theme, cx, "home-quick");
            content = content.child(div().w_full().flex().flex_col().gap(px(10.0)).child(header).child(grid));
        }

        for (idx, section) in self.shelves.iter().enumerate() {
            let shown = section.shown_title();
            let strapline = section.shown_strapline();
            let header = self.section_header(
                &section.title,
                &shown,
                strapline.as_deref(),
                section.strapline_thumb.as_deref(),
                theme,
                cx,
            );
            let body = if home::is_long_listens(&section.title) {
                self.speed_dial_grid(&shown, &section.items, 4, compact, theme, cx, &format!("home-long-{idx}"))
            } else {
                let songs = section.items.iter().filter(|item| item.kind == ItemKind::Song).count();
                let song_heavy = songs >= 3usize.max((section.items.len() as f64 * 0.66) as usize);
                if song_heavy {
                    self.song_list(&section.items, &shown, compact, theme, &format!("home-list-{idx}"), cx)
                } else {
                    self.card_strip(&section.items, &shown, compact, theme, &format!("home-strip-{idx}"), cx)
                }
            };
            content = content.child(div().w_full().flex().flex_col().gap(px(10.0)).child(header).child(body));
        }

        div()
            .id("home-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(div().w_full().flex().justify_center().child(content))
            .into_any_element()
    }

    fn section_header(
        &self,
        key: &str,
        shown: &str,
        strapline: Option<&str>,
        strapline_thumb: Option<&str>,
        theme: &AppTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut header = div().w_full().flex().flex_row().items_center().gap(px(10.0));
        if let Some(thumb) = strapline_thumb {
            header = header.child(cover_art(&self.core.cover, thumb, "", 30.0, 6.0, theme.card_bg, theme.dim_fg));
        } else if let Some(icon_name) = section_icon_name(key) {
            header = header.child(icon(icon_name, 20.0, theme.dim_fg));
        }
        let mut titles = div().flex().flex_col().min_w_0();
        if let Some(strapline) = strapline.filter(|s| !s.is_empty()) {
            titles = titles.child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.dim_fg)
                    .child(strapline.to_uppercase()),
            );
        }
        titles = titles.child(
            div()
                .text_size(px(18.0))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.fg)
                .truncate()
                .child(shown.to_owned()),
        );
        header = header.child(titles);
        if key == local_feed::LISTEN_AGAIN_TITLE {
            header = header.child(div().flex_1());
            let accent = theme.accent_text;
            header = header.child(
                div()
                    .id("home-history-link")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .cursor_pointer()
                    .text_size(px(13.0))
                    .text_color(theme.dim_fg)
                    .hover(move |style| style.text_color(accent))
                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.root.update(cx, |root, cx| root.open_history(cx));
                    }))
                    .child(tr!("History"))
                    .child(icon(IconName::ChevronRight, 14.0, theme.dim_fg)),
            );
        }
        header.into_any_element()
    }

    fn speed_dial_grid(
        &self,
        shelf: &str,
        items: &[MediaItem],
        cols: usize,
        compact: bool,
        theme: &AppTheme,
        cx: &mut Context<Self>,
        id_prefix: &str,
    ) -> AnyElement {
        let pool = playable_pool(items);
        let cols = cols.max(1);
        let mut grid = div().w_full().flex().flex_col().gap(px(8.0));
        for (row_idx, chunk) in items.chunks(cols).enumerate() {
            let mut row = div().w_full().flex().flex_row().items_stretch().gap(px(8.0));
            for (col_idx, item) in chunk.iter().enumerate() {
                let id = format!("{id_prefix}-tile-{row_idx}-{col_idx}-{}", item.id);
                row = row.child(self.speed_tile(item, &pool, shelf, compact, theme, cx, id));
            }
            for _ in chunk.len()..cols {
                row = row.child(div().flex_1().min_w_0());
            }
            grid = grid.child(row);
        }
        grid.into_any_element()
    }

    fn speed_tile(
        &self,
        item: &MediaItem,
        pool: &[MediaItem],
        shelf: &str,
        compact: bool,
        theme: &AppTheme,
        cx: &mut Context<Self>,
        id: String,
    ) -> AnyElement {
        let playing = self.core.state().is_playing_id(&item.id);
        let title_color = if playing { theme.playing_fg } else { theme.fg };
        let sub_color = if playing { theme.playing_fg } else { theme.dim_fg };
        let hover = theme.card_hover;
        let cover_bg = theme.card_bg;
        let dim = theme.dim_fg;
        let cover_size = if compact { 44.0 } else { 56.0 };
        let item_c = item.clone();
        let pool_c = pool.to_vec();
        let shelf_c = shelf.to_owned();
        let click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
            activate_item_with_radio(&this.core, &this.root, &item_c, &pool_c, &shelf_c, cx);
            cx.notify();
        });
        let menu = item_context_menu(&self.core, &self.root, item, pool, shelf, None, false);
        let cover = div()
            .size(px(cover_size))
            .flex_none()
            .rounded(px(8.0))
            .overflow_hidden()
            .bg(cover_bg)
            .child(cover_art(
                &self.core.cover,
                item.thumb.as_deref().unwrap_or(""),
                &item.id,
                cover_size,
                8.0,
                cover_bg,
                dim,
            ));
        let mut tile = div()
            .id(id)
            .flex_1()
            .min_w_0()
            .cursor_pointer()
            .rounded(px(12.0))
            .p(px(10.0))
            .when(playing, |this| this.bg(theme.playing_bg))
            .hover(move |style| style.bg(hover))
            .on_click(click)
            .context_menu(menu);
        if compact {
            tile = tile
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .child(cover)
                .child(
                    div()
                        .w_full()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(title_color)
                        .line_clamp(2)
                        .child(item.title.clone()),
                )
                .child(
                    div()
                        .w_full()
                        .text_size(px(10.0))
                        .text_color(sub_color)
                        .truncate()
                        .child(item.kind_word()),
                );
        } else {
            tile = tile
                .flex()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(cover)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(title_color)
                                .line_clamp(2)
                                .child(item.title.clone()),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .child(icon(kind_icon_name(item), 12.0, sub_color))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(sub_color)
                                        .truncate()
                                        .child(item.kind_word()),
                                ),
                        ),
                );
        }
        tile.into_any_element()
    }

    fn song_list(
        &self,
        items: &[MediaItem],
        shelf: &str,
        compact: bool,
        theme: &AppTheme,
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pool = playable_pool(items);
        let mut list = div()
            .w_full()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.card_bg)
            .overflow_hidden()
            .flex()
            .flex_col();
        for (idx, item) in items.iter().enumerate() {
            if idx > 0 {
                list = list.child(div().w_full().h(px(1.0)).bg(theme.border));
            }
            let item_c = item.clone();
            let pool_c = pool.clone();
            let shelf_c = shelf.to_owned();
            let click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
                activate_item_with_radio(&this.core, &this.root, &item_c, &pool_c, &shelf_c, cx);
                cx.notify();
            });
            let menu = item_context_menu(&self.core, &self.root, item, &pool, shelf, None, false);
            let subtitle = home_subtitle(item);
            let like = if item.kind.is_playable() {
                let status = effective_like_status(&self.core, item);
                let like_item = item.clone();
                let like_click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    toggle_like(&this.core, &like_item);
                    cx.notify();
                });
                Some(like_button_el(format!("{id_prefix}-like-{idx}"), status, theme, like_click))
            } else {
                None
            };
            let menu_button = if item.id.is_empty() {
                None
            } else {
                Some(item_menu_button(
                    format!("{id_prefix}-menu-{idx}"),
                    &self.core,
                    &self.root,
                    item,
                    &pool,
                    shelf,
                    None,
                    false,
                    theme,
                ))
            };
            let row = list_row(
                &self.core,
                item,
                &subtitle,
                true,
                item.kind.is_playable() && !compact,
                theme,
                format!("{id_prefix}-row-{idx}-{}", item.id),
                click,
                menu,
                like,
                menu_button,
            );
            list = list.child(row);
        }
        list.into_any_element()
    }

    fn card_strip(
        &self,
        items: &[MediaItem],
        shelf: &str,
        compact: bool,
        theme: &AppTheme,
        id_prefix: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pool = playable_pool(items);
        let size = if compact { 130.0 } else { 150.0 };
        let spacing = if compact { 8.0 } else { 16.0 };
        let mut strip = div().id(format!("{id_prefix}-scroll")).w_full().overflow_x_scroll().child(
            div().flex().flex_row().gap(px(spacing)).pb(px(4.0)),
        );
        for (idx, item) in items.iter().enumerate() {
            let item_c = item.clone();
            let pool_c = pool.clone();
            let shelf_c = shelf.to_owned();
            let click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
                activate_item_with_radio(&this.core, &this.root, &item_c, &pool_c, &shelf_c, cx);
                cx.notify();
            });
            let menu = item_context_menu(&self.core, &self.root, item, &pool, shelf, None, false);
            strip = strip.child(media_card(
                &self.core,
                item,
                size,
                2,
                theme,
                format!("{id_prefix}-card-{idx}-{}", item.id),
                click,
                menu,
            ));
        }
        strip.into_any_element()
    }
}

impl Render for HomePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme_for(cx);
        let compact = window.viewport_size().width < px(500.0);
        if self.loading && !self.loaded {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .child(spinner(&theme))
                .child(muted(tr!("Loading…"), 14.0, &theme))
                .into_any_element();
        }
        if let Some(error) = self.error {
            let (leading, title, description, show_retry) = match error {
                HomeError::Offline => (
                    IconName::WifiOff,
                    tr!("You're offline"),
                    tr!("Home requires an internet connection.\nYour downloaded songs are still available."),
                    false,
                ),
                HomeError::Empty => (IconName::House, tr!("Home"), tr!("Your music feed will appear here."), true),
                HomeError::Failed => (
                    IconName::TriangleAlert,
                    tr!("Couldn't load Home"),
                    tr!("Try refreshing in a moment."),
                    true,
                ),
            };
            let action = show_retry.then(|| self.status_action(&theme, cx));
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(status_block(leading, title, description, &theme, action))
                .into_any_element();
        }
        self.render_feed(compact, &theme, cx).into_any_element()
    }
}

// -- shared page helpers ----------------------------------------------------

pub(crate) fn playable_pool(items: &[MediaItem]) -> Vec<MediaItem> {
    items.iter().filter(|item| item.kind.is_playable()).cloned().collect()
}

fn radio_instead(core: &CoreRef, item: &MediaItem, from: &str) -> bool {
    if !item.kind.is_playable() {
        return false;
    }
    let enabled = core.paths.read_prefs().get(RADIO_PREF).and_then(|value| value.as_bool()).unwrap_or(false);
    if !enabled {
        return false;
    }
    let Some(track) = item.to_track() else { return false };
    core.player.play_then_radio(vec![track], 0, &item.id, from);
    true
}

fn play_pool(core: &CoreRef, item: &MediaItem, pool: &[MediaItem], from: &str, with_radio: bool) {
    let mut tracks: Vec<Track> = pool.iter().filter_map(MediaItem::to_track).collect();
    let mut index = tracks.iter().position(|track| track.video_id.as_str() == item.id).unwrap_or(0);
    if tracks.is_empty() {
        let Some(track) = item.to_track() else { return };
        tracks = vec![track];
        index = 0;
    }
    if with_radio {
        let seed = tracks.last().map(|track| track.video_id.0.clone()).unwrap_or_default();
        core.player.play_then_radio(tracks, index, &seed, from);
    } else {
        core.player.play_tracks(tracks, index, false, QueueSource::shelf(from), false);
    }
}

pub(crate) fn activate_item<C: AppContext>(
    core: &CoreRef,
    root: &Entity<AppRoot>,
    item: &MediaItem,
    pool: &[MediaItem],
    from: &str,
    cx: &mut C,
) {
    if item.kind.is_playable() {
        if radio_instead(core, item, from) {
            return;
        }
        play_pool(core, item, pool, from, false);
        return;
    }
    navigate_item(root, item, cx);
}

pub(crate) fn activate_item_with_radio<C: AppContext>(
    core: &CoreRef,
    root: &Entity<AppRoot>,
    item: &MediaItem,
    pool: &[MediaItem],
    from: &str,
    cx: &mut C,
) {
    if !item.kind.is_playable() {
        navigate_item(root, item, cx);
        return;
    }
    if radio_instead(core, item, from) {
        return;
    }
    play_pool(core, item, pool, from, true);
}

pub(crate) fn navigate_item<C: AppContext>(root: &Entity<AppRoot>, item: &MediaItem, cx: &mut C) {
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
                root.update(cx, |root, cx| root.open_playlist(id, title, thumb, true, cx));
            }
        }
        ItemKind::Playlist => {
            if !item.id.is_empty() {
                let id = item.id.clone();
                let title = item.title.clone();
                let thumb = item.thumb.clone();
                root.update(cx, |root, cx| root.open_playlist(id, title, thumb, false, cx));
            }
        }
        ItemKind::Artist => {
            let id = Some(item.id.clone());
            let name = item.title.clone();
            root.update(cx, |root, cx| root.open_artist(id, name, cx));
        }
        _ => {}
    }
}

pub(crate) fn effective_like_status(core: &CoreRef, item: &MediaItem) -> LikeStatus {
    if let Some(status) = core.net.client().known_like_status(&item.id) {
        return status;
    }
    if !core.net.client().auth_state().has_session() {
        return if core.local.is_liked(&item.id) { LikeStatus::Like } else { LikeStatus::Indifferent };
    }
    item.like_status.unwrap_or(LikeStatus::Indifferent)
}

pub(crate) fn toggle_like(core: &CoreRef, item: &MediaItem) {
    let current = effective_like_status(core, item);
    let next = if current == LikeStatus::Like { LikeStatus::Indifferent } else { LikeStatus::Like };
    let track = item.to_track();
    core.player.rate(VideoId(item.id.clone()), next, track);
}

pub(crate) fn kind_icon_name(item: &MediaItem) -> IconName {
    if item.is_live {
        return IconName::Radio;
    }
    match item.item_type.as_deref() {
        Some("Podcast" | "Episode") => IconName::MicVocal,
        Some("Profile") => IconName::User,
        _ => match item.kind {
            ItemKind::Song => IconName::Music,
            ItemKind::Video => IconName::Video,
            ItemKind::Album => IconName::Disc3,
            ItemKind::Playlist => IconName::ListMusic,
            ItemKind::Artist => IconName::User,
        },
    }
}

fn section_icon_name(title: &str) -> Option<IconName> {
    home::section_icon(title).map(|name| match name {
        "media-optical-symbolic" => IconName::Disc3,
        "starred-symbolic" | "star-new-symbolic" => IconName::Star,
        "compass2-symbolic" => IconName::Compass,
        "media-playback-start-symbolic" => IconName::Play,
        "media-playlist-shuffle-symbolic" => IconName::Shuffle,
        "video-x-generic-symbolic" => IconName::Film,
        "emoji-objects-symbolic" => IconName::Sparkles,
        _ => IconName::Music,
    })
}

fn home_subtitle(item: &MediaItem) -> String {
    let mut parts = vec![item.kind_word()];
    let detail = item.detail();
    if !detail.is_empty() {
        parts.push(detail);
    }
    parts.join(" · ")
}

pub(crate) fn card_subtitle(item: &MediaItem) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(year) = item.year.as_deref().filter(|year| !year.is_empty()) {
        parts.push(year.to_owned());
    }
    if let Some(kind) = item.item_type.as_deref().filter(|kind| !kind.is_empty()) {
        if !parts.iter().any(|part| part.eq_ignore_ascii_case(kind)) {
            parts.push(crate::i18n::gettext(kind));
        }
    }
    if !parts.is_empty() {
        return parts.join(" • ");
    }
    if item.kind == ItemKind::Playlist {
        if let Some(description) = item.description.as_deref().filter(|description| !description.is_empty()) {
            return crate::i18n::youtube(description);
        }
    }
    let artists = item.artists_text();
    if !artists.is_empty() {
        return artists;
    }
    item.description
        .as_deref()
        .or(item.subscribers.as_deref())
        .map(crate::i18n::youtube)
        .unwrap_or_default()
}

pub(crate) fn like_button_el(
    id: String,
    status: LikeStatus,
    theme: &AppTheme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let hover = theme.hover;
    div()
        .id(id)
        .flex_none()
        .size(px(32.0))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .on_click(on_click)
        .child(icon(like_icon(status), 16.0, like_color(status, theme)))
        .into_any_element()
}

pub(crate) fn list_row(
    core: &CoreRef,
    item: &MediaItem,
    subtitle: &str,
    show_kind_icon: bool,
    show_duration: bool,
    theme: &AppTheme,
    id: String,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    trailing_like: Option<AnyElement>,
    trailing_menu: Option<AnyElement>,
) -> AnyElement {
    let playing = core.state().is_playing_id(&item.id);
    let title_color = if playing { theme.playing_fg } else { theme.fg };
    let sub_color = if playing { theme.playing_fg } else { theme.dim_fg };
    let hover = theme.hover;
    let cover_bg = theme.card_bg;
    let dim = theme.dim_fg;
    let duration = if show_duration { item.duration_text() } else { None };

    let mut title_row = div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .min_w_0()
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(title_color)
                .truncate()
                .child(item.title.clone()),
        );
    if item.explicit {
        title_row = title_row.child(explicit_badge(theme));
    }

    let mut subtitle_row = div().flex().flex_row().items_center().gap(px(4.0)).min_w_0();
    if show_kind_icon {
        subtitle_row = subtitle_row.child(icon(kind_icon_name(item), 12.0, sub_color));
    }
    if !subtitle.is_empty() {
        subtitle_row = subtitle_row.child(
            div()
                .text_size(px(12.0))
                .text_color(sub_color)
                .truncate()
                .child(subtitle.to_owned()),
        );
    }

    let mut row = div()
        .id(id)
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .px(px(12.0))
        .py(px(8.0))
        .cursor_pointer()
        .when(playing, |this| this.bg(theme.playing_bg))
        .hover(move |style| style.bg(hover))
        .on_click(click)
        .context_menu(menu)
        .child(
            div()
                .size(px(56.0))
                .flex_none()
                .rounded(px(8.0))
                .overflow_hidden()
                .bg(cover_bg)
                .child(cover_art(
                    &core.cover,
                    item.thumb.as_deref().unwrap_or(""),
                    &item.id,
                    56.0,
                    8.0,
                    cover_bg,
                    dim,
                )),
        )
        .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.0)).child(title_row).child(subtitle_row));

    if let Some(duration) = duration {
        row = row.child(div().w(px(44.0)).flex_none().text_size(px(12.0)).text_color(dim).child(duration));
    }
    if let Some(like) = trailing_like {
        row = row.child(like);
    }
    if let Some(menu_button) = trailing_menu {
        row = row.child(menu_button);
    }
    row.into_any_element()
}

pub(crate) fn media_card(
    core: &CoreRef,
    item: &MediaItem,
    size: f32,
    title_lines: usize,
    theme: &AppTheme,
    id: String,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
) -> AnyElement {
    let playing = core.state().is_playing_id(&item.id);
    let title_color = if playing { theme.playing_fg } else { theme.fg };
    let sub_color = if playing { theme.playing_fg } else { theme.dim_fg };
    let hover = theme.hover;
    let cover_bg = theme.card_bg;
    let dim = theme.dim_fg;
    let accent = theme.accent;
    let subtitle = card_subtitle(item);
    let title = item.shown_title();

    let cover = div()
        .size(px(size))
        .flex_none()
        .rounded(px(12.0))
        .overflow_hidden()
        .when(playing, |this| this.border_2().border_color(accent))
        .child(cover_art(
            &core.cover,
            item.thumb.as_deref().unwrap_or(""),
            &item.id,
            size,
            12.0,
            cover_bg,
            dim,
        ));

    div()
        .id(id)
        .w(px(size))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .cursor_pointer()
        .rounded(px(12.0))
        .hover(move |style| style.bg(hover))
        .on_click(click)
        .context_menu(menu)
        .child(cover)
        .child(
            div()
                .w_full()
                .px(px(4.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(title_color)
                .line_clamp(title_lines)
                .child(title),
        )
        .when(!subtitle.is_empty(), |this| {
            this.child(
                div()
                    .w_full()
                    .px(px(4.0))
                    .text_size(px(12.0))
                    .text_color(sub_color)
                    .truncate()
                    .child(subtitle),
            )
        })
        .into_any_element()
}

pub(crate) fn item_link(item: &MediaItem) -> String {
    match item.kind {
        ItemKind::Song | ItemKind::Video => {
            format!("https://music.youtube.com/watch?v={}", crate::net::twins::preferred_id(&item.id))
        }
        ItemKind::Playlist => format!("https://music.youtube.com/playlist?list={}", item.id),
        ItemKind::Album => format!("https://music.youtube.com/browse/{}", item.id),
        ItemKind::Artist => format!("https://music.youtube.com/channel/{}", item.id),
    }
}

pub(crate) fn item_context_menu(
    core: &CoreRef,
    root: &Entity<AppRoot>,
    item: &MediaItem,
    pool: &[MediaItem],
    shelf: &str,
    album: Option<(String, String)>,
    debug_json: bool,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let core = core.clone();
    let root = root.clone();
    let item = item.clone();
    let pool = pool.to_vec();
    let shelf = shelf.to_owned();
    move |menu: PopupMenu, _window: &mut Window, _cx: &mut Context<PopupMenu>| -> PopupMenu {
        build_item_menu(
            menu,
            core.clone(),
            root.clone(),
            item.clone(),
            pool.clone(),
            shelf.clone(),
            album.clone(),
            debug_json,
        )
    }
}

pub(crate) fn item_menu_button(
    id: String,
    core: &CoreRef,
    root: &Entity<AppRoot>,
    item: &MediaItem,
    pool: &[MediaItem],
    shelf: &str,
    album: Option<(String, String)>,
    debug_json: bool,
    theme: &AppTheme,
) -> AnyElement {
    let builder = item_context_menu(core, root, item, pool, shelf, album, debug_json);
    Button::new(id)
        .ghost()
        .icon(icon(IconName::EllipsisVertical, 16.0, theme.dim_fg))
        .dropdown_menu(builder)
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CollectionMode {
    Play,
    Next,
    Queue,
}

async fn fetch_collection(api: Arc<dyn Browse>, item: MediaItem) -> (Vec<Track>, Option<String>) {
    let fetched = if item.kind == ItemKind::Album && item.id.starts_with("MPRE") {
        crate::net::playlists::get_album(&*api, &item.id).await
    } else {
        let playlist_id = item.playlist_id.as_deref().unwrap_or(item.id.as_str());
        crate::net::playlists::get_playlist(&*api, playlist_id, None).await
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

fn load_collection(core: CoreRef, root: Entity<AppRoot>, item: MediaItem, mode: CollectionMode, cx: &mut App) {
    let api: Arc<dyn Browse> = core.net.client().api();
    let wanted = item.clone();
    let handle = core.net.spawn(async move { fetch_collection(api, wanted).await });
    let core_c = core.clone();
    let root_c = root.clone();
    cx.spawn(async move |cx| {
        let tracks = match handle.await {
            Ok((tracks, _)) => tracks,
            Err(err) => {
                tracing::warn!(%err, "collection task failed");
                Vec::new()
            }
        };
        cx.update(|cx| apply_collection(&core_c, &root_c, &item, mode, tracks, cx));
    })
    .detach();
}

fn apply_collection(core: &CoreRef, root: &Entity<AppRoot>, item: &MediaItem, mode: CollectionMode, tracks: Vec<Track>, cx: &mut App) {
    let tracks: Vec<Track> = tracks.into_iter().filter(|track| !track.video_id.0.is_empty() && track.is_available).collect();
    if tracks.is_empty() {
        root.update(cx, |root, cx| root.toast(tr!("Nothing to play"), cx));
        return;
    }
    let count = tracks.len();
    match mode {
        CollectionMode::Play => {
            let source = QueueSource::new(item.id.clone(), item.title.clone());
            core.player.play_tracks(tracks, 0, false, Some(source), false);
        }
        CollectionMode::Next => {
            core.player.add_to_queue(tracks, true);
            let message = trn!("Playing {n} track next", "Playing {n} tracks next", count);
            root.update(cx, |root, cx| root.toast(message, cx));
        }
        CollectionMode::Queue => {
            core.player.add_to_queue(tracks, false);
            let message = trn!("Added {n} track to queue", "Added {n} tracks to queue", count);
            root.update(cx, |root, cx| root.toast(message, cx));
        }
    }
}

fn collection_radio(core: CoreRef, root: Entity<AppRoot>, item: MediaItem, cx: &mut App) {
    root.update(cx, |root, cx| root.toast(tr!("Starting radio..."), cx));
    let known = item
        .playlist_id
        .clone()
        .or_else(|| (!item.id.starts_with("MPRE")).then(|| item.id.trim_start_matches("VL").to_owned()));
    let seed = |id: &str| if id.starts_with("RD") { id.to_owned() } else { format!("RDAMPL{id}") };
    if let Some(id) = known {
        core.player.start_radio(None, Some(seed(&id)), &item.title);
        return;
    }
    let api: Arc<dyn Browse> = core.net.client().api();
    let wanted = item.clone();
    let handle = core.net.spawn(async move { fetch_collection(api, wanted).await });
    let core_c = core.clone();
    let root_c = root.clone();
    let title = item.title.clone();
    cx.spawn(async move |cx| {
        let (_, audio_id) = handle.await.unwrap_or_else(|err| {
            tracing::warn!(%err, "collection radio task failed");
            (Vec::new(), None)
        });
        cx.update(|cx| match audio_id {
            Some(id) if !id.is_empty() => {
                let seed_id = if id.starts_with("RD") { id } else { format!("RDAMPL{id}") };
                core_c.player.start_radio(None, Some(seed_id), &title);
            }
            _ => {
                root_c.update(cx, |root, cx| root.toast(tr!("Radio unavailable"), cx));
            }
        });
    })
    .detach();
}

fn start_artist_radio(core: CoreRef, root: Entity<AppRoot>, item: MediaItem, cx: &mut App) {
    root.update(cx, |root, cx| root.toast(tr!("Starting radio..."), cx));
    let api: Arc<dyn Browse> = core.net.client().api();
    let id = item.id.clone();
    let handle = core.net.spawn(async move { crate::net::artist::get_artist(api, &id).await });
    let core_c = core.clone();
    let root_c = root.clone();
    cx.spawn(async move |cx| {
        let outcome = handle.await;
        cx.update(|cx| match outcome {
            Ok(Ok(artist)) => {
                let top_song = artist
                    .songs
                    .as_ref()
                    .and_then(|section| section.results.first())
                    .map(|track| track.video_id.0.clone())
                    .filter(|id| !id.is_empty());
                match (artist.radio_id, top_song) {
                    (Some(radio), _) => core_c.player.start_radio(None, Some(radio), &artist.name),
                    (None, Some(seed)) => core_c.player.start_radio(Some(seed), None, &artist.name),
                    (None, None) => {
                        root_c.update(cx, |root, cx| root.toast(tr!("Radio unavailable"), cx));
                    }
                }
            }
            _ => {
                root_c.update(cx, |root, cx| root.toast(tr!("Radio unavailable"), cx));
            }
        });
    })
    .detach();
}

fn build_item_menu(
    mut menu: PopupMenu,
    core: CoreRef,
    root: Entity<AppRoot>,
    item: MediaItem,
    pool: Vec<MediaItem>,
    shelf: String,
    album: Option<(String, String)>,
    debug_json: bool,
) -> PopupMenu {
    let online = core.online.is_online();
    if item.kind.is_playable() {
        {
            let (core1, root1, item1, pool1, shelf1) = (core.clone(), root.clone(), item.clone(), pool.clone(), shelf.clone());
            menu = menu.item(PopupMenuItem::new(tr!("Play")).on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                activate_item(&core1, &root1, &item1, &pool1, &shelf1, cx);
            }));
        }
        let tracks: Vec<Track> = {
            let mut tracks: Vec<Track> = pool.iter().filter_map(MediaItem::to_track).collect();
            if tracks.is_empty() {
                if let Some(track) = item.to_track() {
                    tracks.push(track);
                }
            }
            tracks
        };
        if !tracks.is_empty() {
            let (core1, root1, tracks1) = (core.clone(), root.clone(), tracks.clone());
            menu = menu.item(PopupMenuItem::new(tr!("Play Next")).on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                core1.player.add_to_queue(tracks1.clone(), true);
                root1.update(cx, |root, cx| root.toast(tr!("Playing next"), cx));
            }));
            let (core1, root1, tracks2) = (core.clone(), root.clone(), tracks.clone());
            menu = menu.item(PopupMenuItem::new(tr!("Add to Queue")).on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                core1.player.add_to_queue(tracks2.clone(), false);
                root1.update(cx, |root, cx| root.toast(tr!("Added to queue"), cx));
            }));
            menu = menu.item(PopupMenuItem::separator());
        }
        let mut had_nav = false;
        if let Some(artist) = item.artists.iter().find(|artist| artist.id.is_some()).cloned() {
            let (root1, id, name) = (root.clone(), artist.id.clone(), artist.name.clone());
            menu = menu.item(PopupMenuItem::new(tr!("Go to Artist")).on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let id = id.clone();
                let name = name.clone();
                root1.update(cx, |root, cx| root.open_artist(id, name, cx));
            }));
            had_nav = true;
        }
        if let Some(album_ref) = item.album.as_ref().filter(|album| album.id.is_some()).cloned() {
            let (root1, id, name) = (root.clone(), album_ref.id.clone().unwrap_or_default(), album_ref.name.clone());
            menu = menu.item(PopupMenuItem::new(tr!("Go to Album")).on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let id = id.clone();
                let name = name.clone();
                root1.update(cx, |root, cx| root.open_playlist(id, name, None, true, cx));
            }));
            had_nav = true;
        }
        if had_nav {
            menu = menu.item(PopupMenuItem::separator());
        }
        if online && !item.id.is_empty() {
            let (core1, root1, vid, title) = (core.clone(), root.clone(), item.id.clone(), item.title.clone());
            menu = menu.item(PopupMenuItem::new(tr!("Start Radio")).on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                core1.player.start_radio(Some(vid.clone()), None, &title);
                root1.update(cx, |root, cx| root.toast(tr!("Starting radio..."), cx));
            }));
        }
        if !item.id.is_empty() {
            if core.downloads.is_downloaded(&item.id) {
                let (core1, root1, vid) = (core.clone(), root.clone(), item.id.clone());
                menu = menu.item(PopupMenuItem::new(tr!("Remove Download")).on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    core1.downloads.delete(&vid);
                    root1.update(cx, |root, cx| root.toast(tr!("Download removed"), cx));
                }));
            } else if let Some(track) = item.to_track() {
                let (core1, root1, album_title, album_id) = (
                    core.clone(),
                    root.clone(),
                    album.as_ref().map(|(title, _)| title.clone()).unwrap_or_default(),
                    album.as_ref().map(|(_, id)| id.clone()).unwrap_or_default(),
                );
                menu = menu.item(PopupMenuItem::new(tr!("Download")).on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    if !core1.online.is_online() {
                        root1.update(cx, |root, cx| root.toast(tr!("Downloads need an internet connection"), cx));
                        return;
                    }
                    core1.downloads.queue_tracks(vec![track.clone()], &album_title, &album_id);
                }));
            }
        }
        if !item.id.is_empty() {
            let (root1, url) = (root.clone(), item_link(&item));
            menu = menu.item(PopupMenuItem::new(tr!("Copy Link")).on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let url = url.clone();
                cx.write_to_clipboard(ClipboardItem::new_string(url));
                root1.update(cx, |root, cx| root.toast(tr!("Link copied"), cx));
            }));
        }
    } else {
        let is_artist = item.kind == ItemKind::Artist;
        let can_queue = !is_artist && !item.id.is_empty() && online;
        if can_queue {
            let actions = [
                (tr!("Play"), CollectionMode::Play),
                (tr!("Play Next"), CollectionMode::Next),
                (tr!("Add to Queue"), CollectionMode::Queue),
            ];
            for (label, mode) in actions {
                let (core1, root1, item1) = (core.clone(), root.clone(), item.clone());
                menu = menu.item(PopupMenuItem::new(label).on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    load_collection(core1.clone(), root1.clone(), item1.clone(), mode, cx);
                }));
            }
            menu = menu.item(PopupMenuItem::separator());
        }
        let open_label = match item.kind {
            ItemKind::Album => tr!("Open Album"),
            ItemKind::Playlist => tr!("Open Playlist"),
            _ => tr!("Go to Artist"),
        };
        {
            let (root1, item1) = (root.clone(), item.clone());
            menu = menu.item(PopupMenuItem::new(open_label).on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                navigate_item(&root1, &item1, cx);
            }));
        }
        if !is_artist {
            if let Some(artist) = item.artists.iter().find(|artist| artist.id.is_some()).cloned() {
                let (root1, id, name) = (root.clone(), artist.id.clone(), artist.name.clone());
                menu = menu.item(PopupMenuItem::new(tr!("Go to Artist")).on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    let id = id.clone();
                    let name = name.clone();
                    root1.update(cx, |root, cx| root.open_artist(id, name, cx));
                }));
            }
        }
        if online && !item.id.is_empty() {
            let (core1, root1, item1) = (core.clone(), root.clone(), item.clone());
            menu = menu.item(PopupMenuItem::new(tr!("Start Radio")).on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                if is_artist {
                    start_artist_radio(core1.clone(), root1.clone(), item1.clone(), cx);
                } else {
                    collection_radio(core1.clone(), root1.clone(), item1.clone(), cx);
                }
            }));
        }
        if !item.id.is_empty() {
            let (root1, url) = (root.clone(), item_link(&item));
            menu = menu.item(PopupMenuItem::new(tr!("Copy Link")).on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let url = url.clone();
                cx.write_to_clipboard(ClipboardItem::new_string(url));
                root1.update(cx, |root, cx| root.toast(tr!("Link copied"), cx));
            }));
        }
    }
    if debug_json {
        let data = item.clone();
        menu = menu.item(PopupMenuItem::new(tr!("Copy JSON (Debug)")).on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            if let Ok(text) = serde_json::to_string_pretty(&data) {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
        }));
    }
    menu
}
