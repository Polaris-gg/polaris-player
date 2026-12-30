//! Listening history page for GPUI.
//!
//! Signed in, the page paints the cached plays from the download library
//! (`history_cache`) and refreshes them from `net::history`. Signed out, it
//! shows the plays kept in `local.db`, grouped under local-time headings.
//! Rows play through the flat history list and their menu can forget a play.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::Sizable as _;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::CoreRef;
use crate::model::{LikeStatus, Track};
use crate::net::browse::Browse;
use crate::net::history::{self, HistoryEntry};
use crate::queue::QueueSource;
use crate::state::PlayerEvent;
use crate::ui::components::{explicit_badge, icon, like_color, like_icon, muted, spinner, status_block, ROW_RADIUS};
use crate::ui::cover::cover_art;
use crate::ui::root::AppRoot;
use crate::ui::theme::{theme_for, AppTheme};

const EMPTY_TEXT: &str = tr_noop!("Your listening history will appear here after you play something.");
const LOCAL_EMPTY_TEXT: &str = tr_noop!("Songs you play without signing in appear here. They stay on this device.");
/// How many local plays the page lists.
const LOCAL_LIMIT: usize = 500;
/// The queue a history row plays is the history itself, not a playlist.
const QUEUE_SOURCE: &str = "HISTORY";

pub struct HistoryPage {
    core: CoreRef,
    root: Entity<AppRoot>,
    entries: Vec<HistoryEntry>,
    query: String,
    loading: bool,
    empty_message: String,
    _subscriptions: Vec<Subscription>,
}

impl HistoryPage {
    pub fn new(core: CoreRef, root: Entity<AppRoot>, cx: &mut Context<Self>) -> Self {
        let hub = core.hub.clone();
        let mut page = Self {
            core,
            root,
            entries: Vec::new(),
            query: String::new(),
            loading: false,
            empty_message: crate::i18n::gettext(EMPTY_TEXT),
            _subscriptions: Vec::new(),
        };
        let sub = cx.subscribe(&hub, |this, _hub, event: &PlayerEvent, cx| {
            if matches!(event, PlayerEvent::Auth) {
                this.reload(cx);
                cx.notify();
            }
        });
        page._subscriptions.push(sub);
        page.reload(cx);
        page
    }

    pub fn set_filter(&mut self, text: &str, cx: &mut Context<Self>) {
        self.query = text.trim().to_lowercase();
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.is_signed_in() {
            self.load_local();
            cx.notify();
            return;
        }
        if self.loading {
            return;
        }
        if !self.core.online.is_online() {
            if self.entries.is_empty() {
                self.empty_message = crate::i18n::gettext("History requires an internet connection.");
            }
            cx.notify();
            return;
        }
        self.loading = true;
        cx.notify();

        let api: Arc<dyn Browse> = self.core.net.client().api();
        let handle = self.core.net.spawn(history::get_history(api));
        cx.spawn(async move |this, cx| {
            let outcome = handle.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match outcome {
                    Ok(Ok(entries)) => {
                        history::cache_history(this.core.downloads.store(), &entries);
                        this.entries = entries;
                        this.empty_message = crate::i18n::gettext(EMPTY_TEXT);
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(%err, "history fetch failed");
                        if this.entries.is_empty() {
                            this.empty_message = if !this.core.online.is_online() {
                                crate::i18n::gettext("History requires an internet connection.")
                            } else {
                                crate::i18n::gettext(EMPTY_TEXT)
                            };
                        }
                    }
                    Err(_) => {
                        if this.entries.is_empty() {
                            this.empty_message = crate::i18n::gettext(EMPTY_TEXT);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn is_signed_in(&self) -> bool {
        self.core.player.state().authenticated()
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.is_signed_in() {
            let cached = history::cached_history(self.core.downloads.store());
            if !cached.is_empty() {
                self.entries = cached;
            }
            self.refresh(cx);
        } else {
            self.loading = false;
            self.entries.clear();
            self.load_local();
            cx.notify();
        }
    }

    fn load_local(&mut self) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(0);
        let mut entries: Vec<HistoryEntry> = Vec::new();
        for (track, played_at) in self.core.local.play_history(LOCAL_LIMIT) {
            let played = local_heading(played_at, now).unwrap_or_else(|| tr_noop!("Earlier").to_owned());
            if entries
                .iter()
                .any(|entry| entry.played.as_str() == played.as_str() && entry.track.video_id == track.video_id)
            {
                continue;
            }
            entries.push(HistoryEntry {
                track,
                played,
                feedback_token: None,
            });
        }
        let empty = entries.is_empty();
        self.entries = entries;
        self.loading = false;
        self.empty_message = if empty {
            crate::i18n::gettext(LOCAL_EMPTY_TEXT)
        } else {
            crate::i18n::gettext(EMPTY_TEXT)
        };
    }

    fn play_from(&mut self, index: usize, _cx: &mut Context<Self>) {
        let tracks: Vec<Track> = self.entries.iter().map(|entry| entry.track.clone()).collect();
        if index >= tracks.len() {
            return;
        }
        let core = self.core.clone();
        core.player.play_tracks(
            tracks,
            index,
            false,
            Some(QueueSource::new(QUEUE_SOURCE, tr!("History"))),
            false,
        );
    }

    fn toggle_like(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(entry) = self.entries.get_mut(index) {
            let next = if entry.track.like_status == LikeStatus::Like {
                LikeStatus::Indifferent
            } else {
                LikeStatus::Like
            };
            entry.track.like_status = next;
            let track = entry.track.clone();
            self.core.player.rate(track.video_id.clone(), next, Some(track));
            cx.notify();
        }
    }

    fn remove_remote_play(&mut self, video_id: String, token: String, cx: &mut Context<Self>) {
        self.entries.retain(|entry| entry.track.video_id.0 != video_id);
        history::forget_cached(self.core.downloads.store(), &video_id);
        if self.entries.is_empty() {
            self.empty_message = crate::i18n::gettext(EMPTY_TEXT);
        }
        cx.notify();
        let api: Arc<dyn Browse> = self.core.net.client().api();
        let _ = self.core.net.spawn(async move {
            if let Err(err) = history::remove_history_items(&*api, vec![token]).await {
                tracing::warn!(%err, "removing a play failed");
            }
        });
    }

    fn remove_local_play(&mut self, video_id: &str, cx: &mut Context<Self>) {
        self.core.local.forget_plays(video_id);
        self.load_local();
        cx.notify();
    }
}

impl Render for HistoryPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme_for(cx);
        let header = div()
            .h_flex()
            .items_center()
            .gap_3()
            .w_full()
            .child(
                div()
                    .text_size(px(26.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.fg)
                    .child(tr!("Listening History")),
            )
            .when(self.loading && !self.entries.is_empty(), |this| {
                this.child(spinner(&theme)).child(muted(tr!("Refreshing..."), 13.0, &theme))
            })
            .child(div().flex_1())
            .child(
                Button::new("history-refresh")
                    .ghost()
                    .small()
                    .rounded_full()
                    .icon(icon(IconName::RefreshCw, 16.0, theme.dim_fg))
                    .tooltip(tr!("Refresh"))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.refresh(cx))),
            );

        let body: AnyElement = if self.entries.is_empty() {
            if self.loading {
                div()
                    .v_flex()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .py(px(64.))
                    .w_full()
                    .child(spinner(&theme))
                    .child(muted(tr!("Loading history..."), 13.0, &theme))
                    .into_any_element()
            } else {
                status_block(
                    IconName::Clock,
                    tr!("Listening History"),
                    self.empty_message.clone(),
                    &theme,
                    None,
                )
                .into_any_element()
            }
        } else {
            let entries = self.entries.clone();
            let mut grouped: Vec<(String, Vec<usize>)> = Vec::new();
            for (index, entry) in entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| matches_query(&entry.track, &self.query))
            {
                match grouped.last_mut() {
                    Some((title, rows)) if title.as_str() == entry.played.as_str() => rows.push(index),
                    _ => grouped.push((entry.played.clone(), vec![index])),
                }
            }
            if grouped.is_empty() {
                status_block(
                    IconName::Search,
                    tr!("No songs match your search"),
                    tr!("Try a different search or clear the filter."),
                    &theme,
                    None,
                )
                .into_any_element()
            } else {
                let page = cx.entity();
                let current_id = self.core.player.state().video_id();
                let section_elements: Vec<AnyElement> = grouped
                    .into_iter()
                    .map(|(heading, rows)| {
                        let row_elements: Vec<AnyElement> = rows
                            .into_iter()
                            .map(|index| {
                                let entry = &entries[index];
                                let playing = self.core.player.state().is_playing_id(&entry.track.video_id.0)
                                    || (!current_id.is_empty()
                                        && entry.track.video_id.0.as_str() == current_id.as_str());
                                history_row(
                                    page.clone(),
                                    self.core.clone(),
                                    self.root.clone(),
                                    &theme,
                                    entry,
                                    index,
                                    playing,
                                )
                            })
                            .collect();
                        div()
                            .v_flex()
                            .gap_1()
                            .w_full()
                            .child(
                                div()
                                    .px(px(10.))
                                    .pt(px(10.))
                                    .pb(px(4.))
                                    .text_size(px(18.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.fg)
                                    .child(crate::i18n::gettext(&heading)),
                            )
                            .children(row_elements)
                            .into_any_element()
                    })
                    .collect();
                div().v_flex().gap_5().w_full().children(section_elements).into_any_element()
            }
        };

        div().size_full().bg(theme.view_bg).child(
            div()
                .id("history-scroll")
                .overflow_y_scroll()
                .size_full()
                .child(
                    div()
                        .v_flex()
                        .w_full()
                        .max_w(px(1024.))
                        .mx_auto()
                        .px(px(24.))
                        .pt(px(20.))
                        .pb(px(32.))
                        .gap_5()
                        .child(header)
                        .child(body),
                ),
        )
    }
}

fn history_row(
    page: Entity<HistoryPage>,
    core: CoreRef,
    root: Entity<AppRoot>,
    theme: &AppTheme,
    entry: &HistoryEntry,
    index: usize,
    playing: bool,
) -> AnyElement {
    let track = &entry.track;
    let vid = track.video_id.0.clone();
    let downloaded = core.downloads.is_downloaded(&vid);
    let subtitle_text = subtitle(track);
    let hover_bg = theme.hover;
    let title_color = if playing { theme.playing_fg } else { theme.fg };

    let click_page = page.clone();
    let menu_page = page.clone();
    let like_page = page.clone();
    let more_page = page;
    let menu_core = core.clone();
    let menu_root = root.clone();
    let menu_entry = entry.clone();
    let context_core = core.clone();
    let context_root = root.clone();
    let context_entry = entry.clone();

    let base = div()
        .id(SharedString::from(format!("history-row-{index}")))
        .h_flex()
        .gap_3()
        .w_full()
        .px(px(10.))
        .py(px(6.))
        .rounded(px(ROW_RADIUS))
        .border_1()
        .border_color(if playing { theme.accent } else { gpui_kit::transparent_black() })
        .bg(if playing {
            theme.playing_bg
        } else {
            gpui_kit::transparent_black()
        })
        .hover(move |style| style.bg(hover_bg))
        .cursor_pointer()
        .on_click(move |_, _, cx| {
            let _ = click_page.update(cx, |this, cx| this.play_from(index, cx));
        })
        .child(cover_art(
            &core.cover,
            track.thumb.as_deref().unwrap_or(""),
            &vid,
            44.0,
            8.0,
            theme.window_bg,
            theme.dim_fg,
        ))
        .child(
            div()
                .v_flex()
                .gap_1()
                .flex_1()
                .min_w_0()
                .child(
                    div()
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
                                .text_color(title_color)
                                .truncate()
                                .child(track.title.clone()),
                        )
                        .when(track.is_explicit, |this| this.child(explicit_badge(theme)))
                        .when(downloaded, |this| {
                            this.child(icon(IconName::FolderDown, 14.0, theme.accent_text))
                        }),
                )
                .when(!subtitle_text.is_empty(), |this| {
                    this.child(
                        div()
                            .w_full()
                            .text_size(px(12.))
                            .text_color(theme.dim_fg)
                            .truncate()
                            .child(subtitle_text),
                    )
                }),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(12.))
                .text_color(theme.dim_fg)
                .child(crate::ui::format_track_time(track.duration_seconds)),
        )
        .child(
            Button::new(SharedString::from(format!("history-like-{index}")))
                .ghost()
                .small()
                .rounded_full()
                .icon(icon(
                    like_icon(track.like_status),
                    16.0,
                    like_color(track.like_status, theme),
                ))
                .tooltip(if track.like_status == LikeStatus::Like {
                    "Unlike"
                } else {
                    "Like"
                })
                .on_click(move |_, _, cx| {
                    let _ = like_page.update(cx, |this, cx| this.toggle_like(index, cx));
                }),
        )
        .child(
            Button::new(SharedString::from(format!("history-menu-{index}")))
                .ghost()
                .small()
                .rounded_full()
                .icon(icon(IconName::Ellipsis, 18.0, theme.dim_fg))
                .tooltip("More Options")
                .dropdown_menu(move |menu, _, _| {
                    build_history_menu(
                        menu,
                        more_page.clone(),
                        menu_core.clone(),
                        menu_root.clone(),
                        index,
                        menu_entry.clone(),
                    )
                }),
        );

    base.context_menu(move |menu, _, _| {
        build_history_menu(
            menu,
            menu_page.clone(),
            context_core.clone(),
            context_root.clone(),
            index,
            context_entry.clone(),
        )
    })
    .into_any_element()
}

fn build_history_menu(
    mut menu: PopupMenu,
    page: Entity<HistoryPage>,
    core: CoreRef,
    root: Entity<AppRoot>,
    index: usize,
    entry: HistoryEntry,
) -> PopupMenu {
    let track = entry.track.clone();
    let vid = track.video_id.0.clone();
    let online = core.online.is_online();

    let page_play = page.clone();
    menu = menu.item(PopupMenuItem::new(tr!("Play")).on_click(move |_, _, cx| {
        let _ = page_play.update(cx, |this, cx| this.play_from(index, cx));
    }));

    if !vid.is_empty() {
        let core_next = core.clone();
        let root_next = root.clone();
        let track_next = track.clone();
        menu = menu.item(PopupMenuItem::new(tr!("Play Next")).on_click(move |_, _, cx| {
            core_next.player.add_to_queue(vec![track_next.clone()], true);
            root_next.update(cx, |root, cx| root.toast(tr!("Playing next"), cx));
        }));

        let core_queue = core.clone();
        let root_queue = root.clone();
        let track_queue = track.clone();
        menu = menu.item(PopupMenuItem::new(tr!("Add to Queue")).on_click(move |_, _, cx| {
            core_queue.player.add_to_queue(vec![track_queue.clone()], false);
            root_queue.update(cx, |root, cx| root.toast(tr!("Added to queue"), cx));
        }));
    }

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
    let track_playlist = track.clone();
    menu = menu.item(PopupMenuItem::new(tr!("Add to Playlist…")).on_click(move |_, window, cx| {
        crate::ui::playlist_dialogs::open_add_to_playlist(
            core_playlist.clone(),
            root_playlist.clone(),
            vec![track_playlist.clone()],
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
            menu = menu.item(PopupMenuItem::new(tr!("Download")).on_click(move |_, _, cx| {
                core_cb.downloads.queue_tracks(vec![track_cb.clone()], "", "");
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

    menu = menu.separator();
    let signed_in = core.player.state().authenticated();
    if signed_in {
        if let Some(token) = entry.feedback_token.clone() {
            let page_cb = page.clone();
            let vid_cb = vid.clone();
            menu = menu.item(
                PopupMenuItem::new(tr!("Remove from History"))
                    .danger()
                    .on_click(move |_, _, cx| {
                        let vid_call = vid_cb.clone();
                        let token_call = token.clone();
                        let _ = page_cb.update(cx, |this, cx| this.remove_remote_play(vid_call, token_call, cx));
                    }),
            );
        }
    } else {
        let page_cb = page.clone();
        let vid_cb = vid.clone();
        menu = menu.item(
            PopupMenuItem::new(tr!("Remove from History"))
                .danger()
                .on_click(move |_, _, cx| {
                    let vid_call = vid_cb.clone();
                    let _ = page_cb.update(cx, |this, cx| this.remove_local_play(&vid_call, cx));
                }),
        );
    }

    menu
}

fn matches_query(track: &Track, query: &str) -> bool {
    let album = track.album.as_ref().map(|album| album.name.as_str()).unwrap_or_default();
    query.is_empty()
        || [track.title.as_str(), track.artist.as_str(), album]
            .iter()
            .any(|text| text.to_lowercase().contains(query))
}

fn subtitle(track: &Track) -> String {
    let album = track.album.as_ref().map(|album| album.name.as_str()).unwrap_or_default();
    match (track.artist.is_empty(), album.is_empty()) {
        (_, true) => track.artist.clone(),
        (true, false) => album.to_owned(),
        (false, false) => format!("{} \u{b7} {album}", track.artist),
    }
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn heading_for(days_ago: i64, month: &str) -> String {
    match days_ago {
        ..=0 => tr_noop!("Today"),
        1 => tr_noop!("Yesterday"),
        2..=6 => tr_noop!("This week"),
        7..=13 => tr_noop!("Last week"),
        _ => month,
    }
    .to_owned()
}

fn local_heading(played_at: i64, now_secs: i64) -> Option<String> {
    let (now_year, now_month, now_day) = local_date(now_secs)?;
    let (played_year, played_month, played_day) = local_date(played_at)?;
    let today = days_from_civil(now_year, now_month, now_day);
    let played = days_from_civil(played_year, played_month, played_day);
    let month_name = MONTHS.get((played_month as usize).saturating_sub(1)).copied().unwrap_or("Earlier");
    Some(heading_for(today - played, &format!("{month_name} {played_year}")))
}

#[cfg(unix)]
fn local_date(unix_secs: i64) -> Option<(i64, u32, u32)> {
    let time = unix_secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let result = unsafe { libc::localtime_r(&time, &mut tm) };
    if result.is_null() {
        return None;
    }
    Some(((tm.tm_year + 1900) as i64, (tm.tm_mon + 1) as u32, tm.tm_mday.max(1) as u32))
}

#[cfg(not(unix))]
fn local_date(unix_secs: i64) -> Option<(i64, u32, u32)> {
    let days = unix_secs.div_euclid(86400);
    Some(civil_from_days(days))
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = ((month + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

#[cfg(not(unix))]
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}
