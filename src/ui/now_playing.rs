//! Now-playing view: the desktop cover view and the compact expanded player.
//! One adaptive entity renders a large cover, metadata, seek bar, transport,
//! visualizer and a Queue / Lyrics panel.

use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::Selectable as _;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::CoreRef;
use crate::model::{LikeStatus, PlaybackStatus, RepeatMode, VideoId};
use crate::state::PlayerEvent;
use crate::ui::components::*;
use crate::ui::cover::cover_art;
use crate::ui::lyrics_view::LyricsView;
use crate::ui::root::AppRoot;
use crate::ui::{format_time, theme};

#[derive(Clone, Copy, PartialEq, Eq)]
enum CompactTab {
    Queue,
    Lyrics,
}

pub struct NowPlaying {
    core: CoreRef,
    root: Entity<AppRoot>,
    seek: Entity<SliderState>,
    seeking: bool,
    seeking_position: f64,
    last_duration: f32,
    lyrics: Entity<LyricsView>,
    show_lyrics: bool,
    compact_tab: CompactTab,
    _subs: Vec<Subscription>,
}

impl NowPlaying {
    pub fn new(core: CoreRef, root: Entity<AppRoot>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let lyrics = cx.new(|cx| LyricsView::new(core.clone(), cx));
        let state = core.player.state();
        let duration = state.duration().max(1.0) as f32;
        let seek = cx.new(|_| SliderState::new().min(0.0).max(duration).step(0.1).default_value(state.position().min(duration as f64) as f32));
        let mut subs = Vec::new();
        {
            let player = core.player.clone();
            subs.push(cx.subscribe_in(&seek, window, move |this, _slider, event: &SliderEvent, _window, cx| match event {
                SliderEvent::Change(value) => {
                    this.seeking = true;
                    this.seeking_position = f64::from(value.start());
                    cx.notify();
                }
                SliderEvent::Release(value) => {
                    let position = f64::from(value.start());
                    this.seeking = false;
                    this.seeking_position = position;
                    player.seek(position);
                    cx.notify();
                }
            }));
        }
        {
            let player = core.player.clone();
            subs.push(cx.subscribe_in(&core.hub, window, move |this, _hub, event: &PlayerEvent, window, cx| {
                match event {
                    PlayerEvent::Status | PlayerEvent::Position | PlayerEvent::Track | PlayerEvent::Queue => {
                        let state = player.state();
                        let duration = state.duration().max(0.0);
                        if this.last_duration != duration as f32 {
                            this.last_duration = duration as f32;
                            this.seek.update(cx, |slider, cx| slider.set_max(duration.max(1.0) as f32, window, cx));
                        }
                        if !this.seeking {
                            let pos = state.position().clamp(0.0, duration.max(0.0)) as f32;
                            this.seek.update(cx, |slider, cx| slider.set_value(pos, window, cx));
                        }
                    }
                    _ => {}
                }
                cx.notify();
            }));
        }

        Self {
            core,
            root,
            seek,
            seeking: false,
            seeking_position: 0.0,
            last_duration: duration,
            lyrics,
            show_lyrics: false,
            compact_tab: CompactTab::Queue,
            _subs: subs,
        }
    }

    fn toggle_like(&mut self, cx: &mut Context<Self>) {
        let state = self.core.player.state();
        let video_id = state.video_id();
        if video_id.is_empty() {
            return;
        }
        let current = LikeStatus::parse(&state.like_status());
        let next = if current == LikeStatus::Like { LikeStatus::Indifferent } else { LikeStatus::Like };
        let known = self.core.player.current_track();
        self.core.player.rate(VideoId(video_id), next, known);
        cx.notify();
    }

    fn cycle_repeat(&mut self, cx: &mut Context<Self>) {
        let next = match self.core.player.repeat_mode() {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::Track,
            RepeatMode::Track => RepeatMode::Off,
        };
        self.core.player.set_repeat(next);
        cx.notify();
    }

    fn open_artist(&mut self, cx: &mut Context<Self>) {
        let Some(track) = self.core.player.current_track() else { return };
        let artist = track.artists.first().cloned();
        let root = self.root.clone();
        root.update(cx, |root, cx| {
            root.open_artist(artist.as_ref().and_then(|a| a.id.clone()), artist.as_ref().map(|a| a.name.clone()).unwrap_or(track.artist.clone()), cx);
        });
    }

    fn render_visualizer(&self, theme: &theme::AppTheme, max_height: f32, window: &Window) -> Div {
        let prefs = self.core.paths.read_prefs();
        let enabled = prefs.get("visualizer_enabled").and_then(|v| v.as_bool()).unwrap_or(true);
        let bars = prefs.get("visualizer_bars").and_then(|v| v.as_u64()).unwrap_or(56).clamp(8, 100) as usize;
        let width = window.viewport_size().width.as_f32();
        let max_bars = ((width - 120.0) / 6.0).clamp(8.0, 100.0) as usize;
        let bars = bars.min(max_bars).max(8);
        let bands = if enabled { self.core.player.pull_visualizer_bands().unwrap_or_default() } else { Vec::new() };
        let playing = self.core.player.state().status() == PlaybackStatus::Playing;
        let mut row = div().h(px(max_height)).w_full().flex().items_end().justify_center().gap(px(2.0)).overflow_hidden();
        for i in 0..bars {
            let value = if playing && !bands.is_empty() {
                let idx = i * bands.len() / bars;
                bands.get(idx).copied().unwrap_or(0.0).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let height = (value * max_height).max(3.0);
            row = row.child(
                div()
                    .w(px(3.0))
                    .flex_none()
                    .h(px(height))
                    .rounded_full()
                    .bg(if value > 0.0 { theme.accent_text.opacity(0.85) } else { theme.border }),
            );
        }
        row
    }

    fn render_transport(&self, theme: &theme::AppTheme, cx: &mut Context<Self>, large: bool) -> Div {
        let state = self.core.player.state();
        let playing = state.status() == PlaybackStatus::Playing;
        let loading = state.status() == PlaybackStatus::Loading;
        let shuffle = state.shuffle();
        let repeat = state.repeat();
        let like = LikeStatus::parse(&state.like_status());
        let play_size = if large { 30.0 } else { 24.0 };
        let side_size = if large { 22.0 } else { 19.0 };
        let repeat_icon = match repeat {
            RepeatMode::Track => IconName::Repeat1,
            _ => IconName::Repeat,
        };

        let play = if loading {
            div().size(px(52.0)).flex().items_center().justify_center().child(spinner(theme)).into_any_element()
        } else {
            Button::new("np-play")
                .primary()
                .rounded_full()
                .icon(icon(transport_icon(playing), play_size, theme.accent_fg))
                .on_click(cx.listener(|this, _, _window, cx| {
                    this.core.player.toggle_play();
                    cx.notify();
                }))
                .into_any_element()
        };

        div()
            .flex()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                Button::new("np-shuffle")
                    .ghost()
                    .rounded_full()
                    .selected(shuffle)
                    .icon(icon(IconName::Shuffle, side_size, if shuffle { theme.accent_text } else { theme.dim_fg }))
                    .tooltip(tr!("Shuffle"))
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.core.player.toggle_shuffle();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("np-prev")
                    .ghost()
                    .rounded_full()
                    .icon(icon(IconName::SkipBack, side_size + 2.0, theme.fg))
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.core.player.previous();
                        cx.notify();
                    })),
            )
            .child(play)
            .child(
                Button::new("np-next")
                    .ghost()
                    .rounded_full()
                    .icon(icon(IconName::SkipForward, side_size + 2.0, theme.fg))
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.core.player.next();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("np-repeat")
                    .ghost()
                    .rounded_full()
                    .icon(icon(repeat_icon, side_size, if repeat == RepeatMode::Off { theme.dim_fg } else { theme.accent_text }))
                    .tooltip(tr!("Repeat"))
                    .on_click(cx.listener(|this, _, _window, cx| this.cycle_repeat(cx))),
            )
            .child(
                Button::new("np-like")
                    .ghost()
                    .rounded_full()
                    .icon(icon(like_icon(like), side_size, like_color(like, theme)))
                    .tooltip(tr!("Like"))
                    .on_click(cx.listener(|this, _, _window, cx| this.toggle_like(cx))),
            )
    }

    fn render_progress(&self, theme: &theme::AppTheme, compact: bool) -> Div {
        let state = self.core.player.state();
        let duration = state.duration();
        let live = state.live();
        let position = if self.seeking { self.seeking_position } else { state.position() };
        let left = if live { tr!("LIVE") } else { format_time(position) };
        let right = if live { String::new() } else { format_time(duration) };
        let mut row = div().w_full().flex().items_center().gap_2();
        if !compact {
            row = row.child(div().w(px(40.0)).text_size(px(12.0)).text_color(theme.dim_fg).text_right().child(left));
        }
        row = row.child(div().flex_1().min_w_0().child(Slider::new(&self.seek).horizontal().disabled(live || duration <= 0.0).w_full()));
        if !compact {
            row = row.child(div().w(px(40.0)).text_size(px(12.0)).text_color(theme.dim_fg).child(right));
        }
        row
    }

    fn render_meta(&self, theme: &theme::AppTheme, compact: bool, cx: &mut Context<Self>) -> Div {
        let state = self.core.player.state();
        let title = state.title();
        let artist = state.artist();
        let title_size = if compact { 20.0 } else { 30.0 };
        let artist_size = if compact { 14.0 } else { 16.0 };
        div()
            .v_flex()
            .items_center()
            .gap_1()
            .w_full()
            .child(
                div()
                    .w_full()
                    .text_center()
                    .text_size(px(title_size))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.fg)
                    .truncate()
                    .child(if title.is_empty() { tr!("Nothing Playing").to_string() } else { title }),
            )
            .child(
                div()
                    .id("np-artist")
                    .cursor_pointer()
                    .text_size(px(artist_size))
                    .text_color(theme.dim_fg)
                    .truncate()
                    .hover(|s| s.text_color(theme.accent_text))
                    .child(artist)
                    .on_click(cx.listener(|this, _, _window, cx| this.open_artist(cx))),
            )
    }

    fn render_desktop_main(&self, theme: &theme::AppTheme, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let state = self.core.player.state();
        let track = self.core.player.current_track();
        let video_id = state.video_id();
        let thumb = state.thumbnail_url();
        let cover_url = track.as_ref().and_then(|t| t.thumb.clone()).unwrap_or(thumb);
        let viewport = window.viewport_size();
        let side = (viewport.height.as_f32() * 0.40).clamp(180.0, 360.0);
        let album = track.as_ref().and_then(|t| t.album.as_ref()).map(|a| a.name.clone()).unwrap_or_default();

        div()
            .id("np-desktop-scroll")
            .v_flex()
            .items_center()
            .gap_4()
            .px(px(28.0))
            .py(px(18.0))
            .w_full()
            .h_full()
            .overflow_y_scroll()
            .child(cover_art(&self.core.cover, &cover_url, &video_id, side, 18.0, theme.card_bg, theme.dim_fg))
            .child(self.render_meta(theme, false, cx))
            .when(!album.is_empty(), |el| el.child(div().text_size(px(13.0)).text_color(theme.dim_fg).truncate().child(album)))
            .child(div().w_full().max_w(px(560.0)).v_flex().gap_2().child(self.render_progress(theme, false)).child(self.render_transport(theme, cx, true)))
            .child(div().w_full().max_w(px(560.0)).child(self.render_visualizer(theme, 56.0, window)))
    }

    fn render_toolbar(&self, theme: &theme::AppTheme, wide: bool, cx: &mut Context<Self>) -> Div {
        let mut bar = div().flex_none().w_full().h_flex().justify_end().gap_2().px(px(12.0)).pt(px(4.0));
        if wide {
            bar = bar.child(
                Button::new("np-toggle-lyrics")
                    .ghost()
                    .rounded_full()
                    .icon(icon(if self.show_lyrics { IconName::Music } else { IconName::MicVocal }, 17.0, theme.fg))
                    .label(if self.show_lyrics { tr!("Player") } else { tr!("Lyrics") })
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.show_lyrics = !this.show_lyrics;
                        cx.notify();
                    })),
            );
        }
        bar.child(
            Button::new("np-queue-toggle")
                .ghost()
                .rounded_full()
                .icon(icon(IconName::ListMusic, 17.0, theme.fg))
                .tooltip(tr!("Queue"))
                .on_click(cx.listener(|this, _, _window, cx| {
                    let root = this.root.clone();
                    root.update(cx, |root, cx| {
                        let show = !root.is_queue_open();
                        root.show_queue(show, cx);
                    });
                })),
        )
    }

    fn render_desktop(&mut self, theme: &theme::AppTheme, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let width = window.viewport_size().width;
        let wide = width >= px(760.0);
        let mut root = div().v_flex().size_full().min_h_0().w_full();
        root = root.child(self.render_toolbar(theme, wide, cx));
        let main = self.render_desktop_main(theme, window, cx);
        if wide && self.show_lyrics {
            root.child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(div().flex_1().min_w_0().min_h_0().h_full().child(main))
                    .child(div().w(px(380.0)).flex_none().min_h_0().h_full().border_l_1().border_color(theme.border).child(self.lyrics.clone())),
            )
        } else if !wide && self.show_lyrics {
            root.child(div().flex_1().min_h_0().w_full().child(self.lyrics.clone()))
        } else {
            root.child(div().flex_1().min_h_0().w_full().child(main))
        }
    }

    fn render_compact(&mut self, theme: &theme::AppTheme, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let state = self.core.player.state();
        let track = self.core.player.current_track();
        let video_id = state.video_id();
        let thumb = state.thumbnail_url();
        let cover_url = track.as_ref().and_then(|t| t.thumb.clone()).unwrap_or(thumb);
        let vp = window.viewport_size();
        let side = (vp.width.as_f32() - 56.0).clamp(150.0, (vp.height.as_f32() * 0.36).clamp(150.0, 300.0));

        let top = div()
            .v_flex()
            .items_center()
            .gap_3()
            .px(px(18.0))
            .pt(px(8.0))
            .pb(px(8.0))
            .w_full()
            .flex_none()
            .child(cover_art(&self.core.cover, &cover_url, &video_id, side, 16.0, theme.card_bg, theme.dim_fg))
            .child(self.render_meta(theme, true, cx))
            .child(div().w_full().child(self.render_progress(theme, true)))
            .child(self.render_transport(theme, cx, false))
            .child(self.render_visualizer(theme, 34.0, window));

        // Queue / Lyrics switcher.
        let mut tabs = div().h_flex().flex_none().gap_2().px(px(16.0)).pb(px(6.0));
        for (label, tab) in [(tr!("Queue"), CompactTab::Queue), (tr!("Lyrics"), CompactTab::Lyrics)] {
            let active = self.compact_tab == tab;
            let selected_bg = theme.selected;
            let tab_bg = theme.card_bg;
            let fg = if active { theme.fg } else { theme.dim_fg };
            tabs = tabs.child(
                div()
                    .id(ElementId::Name(format!("np-tab-{label}").into()))
                    .flex_1()
                    .flex()
                    .justify_center()
                    .py(px(7.0))
                    .rounded_full()
                    .cursor_pointer()
                    .when(active, move |s| s.bg(selected_bg))
                    .when(!active, move |s| s.bg(tab_bg))
                    .text_size(px(13.0))
                    .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                    .text_color(fg)
                    .child(label)
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.compact_tab = tab;
                        cx.notify();
                    })),
            );
        }

        let body: AnyElement = match self.compact_tab {
            CompactTab::Queue => {
                let panel = self.root.read(cx).queue_panel_entity();
                panel.into_any_element()
            }
            CompactTab::Lyrics => self.lyrics.clone().into_any_element(),
        };

        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .w_full()
            .child(top)
            .child(tabs)
            .child(div().flex_1().min_h_0().w_full().child(body))
    }
}

impl Render for NowPlaying {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::theme(cx);
        let compact = window.viewport_size().width < px(500.0);
        if compact {
            self.render_compact(&theme, window, cx)
        } else {
            self.render_desktop(&theme, window, cx)
        }
    }
}
