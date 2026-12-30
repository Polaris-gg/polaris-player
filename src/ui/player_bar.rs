//! Bottom transport bar: now playing summary, seek, transport, like, volume,
//! queue toggle and expand toggle.

use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::Selectable as _;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::CoreRef;
use crate::model::{LikeStatus, PlaybackStatus, VideoId};
use crate::state::PlayerEvent;
use crate::ui::components::*;
use crate::ui::cover::cover_art;
use crate::ui::root::AppRoot;
use crate::ui::theme;
use crate::ui::format_time;

pub struct PlayerBar {
    core: CoreRef,
    root: Entity<AppRoot>,
    seek: Entity<SliderState>,
    volume: Entity<SliderState>,
    seeking: bool,
    seeking_position: f64,
    last_duration: f32,
    _subs: Vec<Subscription>,
}

impl PlayerBar {
    pub fn new(core: CoreRef, root: Entity<AppRoot>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = core.player.state();
        let duration = state.duration().max(1.0) as f32;
        let seek = cx.new(|_| SliderState::new().min(0.0).max(duration).step(0.1).default_value(state.position().min(duration as f64) as f32));
        let volume = cx.new(|_| SliderState::new().min(0.0).max(100.0).step(1.0).default_value((state.volume() * 100.0) as f32));

        let mut subs = Vec::new();
        {
            let player = core.player.clone();
            subs.push(cx.subscribe_in(&seek, window, move |this, _slider, event: &SliderEvent, window, cx| match event {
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
            subs.push(cx.subscribe_in(&volume, window, move |_this, _slider, event: &SliderEvent, _window, _cx| {
                let value = match event {
                    SliderEvent::Change(value) | SliderEvent::Release(value) => value.start(),
                };
                player.set_volume(f64::from(value) / 100.0);
            }));
        }
        {
            let player = core.player.clone();
            subs.push(cx.subscribe_in(&core.hub, window, move |this, _hub, event: &PlayerEvent, window, cx| {
                match event {
                    PlayerEvent::Status | PlayerEvent::Position | PlayerEvent::Track | PlayerEvent::Queue | PlayerEvent::Auth => {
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
                        if matches!(event, PlayerEvent::Status | PlayerEvent::Track) {
                            this.seek.update(cx, |slider, cx| slider.set_max(duration.max(1.0) as f32, window, cx));
                        }
                    }
                    PlayerEvent::Volume => {
                        let volume = (player.state().volume() * 100.0) as f32;
                        this.volume.update(cx, |slider, cx| slider.set_value(volume, window, cx));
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
            volume,
            seeking: false,
            seeking_position: 0.0,
            last_duration: duration,
            _subs: subs,
        }
    }

    fn toggle_queue(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        root.update(cx, |root, cx| {
            let show = !root.is_queue_open();
            root.show_queue(show, cx);
        });
    }

    fn toggle_expanded(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        root.update(cx, |root, cx| {
            let expanded = !root.is_expanded();
            root.set_expanded(expanded, cx);
        });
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

    fn open_artist(&mut self, cx: &mut Context<Self>) {
        let Some(track) = self.core.player.current_track() else { return };
        let artist = track.artists.first().cloned();
        let root = self.root.clone();
        root.update(cx, |root, cx| {
            root.open_artist(artist.as_ref().and_then(|a| a.id.clone()), artist.as_ref().map(|a| a.name.clone()).unwrap_or(track.artist.clone()), cx);
        });
    }

    fn render_desktop(&mut self, theme: &theme::AppTheme, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let state = self.core.player.state();
        let track = self.core.player.current_track();
        let title = state.title();
        let artist = state.artist();
        let video_id = state.video_id();
        let thumb = state.thumbnail_url();
        let status = state.status();
        let duration = state.duration();
        let live = state.live();
        let position = if self.seeking { self.seeking_position } else { state.position() };
        let like = LikeStatus::parse(&state.like_status());
        let volume = state.volume();
        let muted = state.muted();
        let playing = status == PlaybackStatus::Playing;
        let loading = status == PlaybackStatus::Loading;
        let cover_url = track.as_ref().and_then(|t| t.thumb.clone()).unwrap_or_else(|| thumb.clone());
        let cover_video = track.as_ref().map(|t| t.video_id.0.clone()).unwrap_or_else(|| video_id.clone());
        let narrow = window.viewport_size().width < px(820.0);
        let queue_open = self.root.read(cx).is_queue_open();
        let expanded = self.root.read(cx).is_expanded();

        let left = div()
            .flex()
            .items_center()
            .gap_3()
            .flex_1()
            .min_w_0()
            .child(cover_art(&self.core.cover, &cover_url, &cover_video, 44.0, 6.0, theme.card_bg, theme.dim_fg))
            .child(
                div()
                    .v_flex()
                    .min_w_0()
                    .gap_0p5()
                    .child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(theme.fg).truncate().child(title))
                    .child(
                        div()
                            .id("player-artist")
                            .text_size(px(12.0))
                            .text_color(theme.dim_fg)
                            .truncate()
                            .cursor_pointer()
                            .hover(|s| s.text_color(theme.accent_text))
                            .child(artist)
                            .on_click(cx.listener(|this, _, _window, cx| this.open_artist(cx))),
                    ),
            )
            .child(
                Button::new("player-like")
                    .ghost()
                    .rounded_full()
                    .icon(icon(like_icon(like), 17.0, like_color(like, theme)))
                    .on_click(cx.listener(|this, _, _window, cx| this.toggle_like(cx))),
            );

        let play_button = if loading {
            div()
                .size(px(34.0))
                .flex()
                .items_center()
                .justify_center()
                .child(spinner(theme))
                .into_any_element()
        } else {
            Button::new("player-play")
                .primary()
                .rounded_full()
                .ghost()
                .icon(icon(transport_icon(playing), 20.0, theme.fg))
                .on_click(cx.listener(|this, _, _window, cx| {
                    this.core.player.toggle_play();
                    cx.notify();
                }))
                .into_any_element()
        };

        let controls = div()
            .flex()
            .items_center()
            .justify_center()
            .gap_2()
            .child(
                Button::new("player-prev")
                    .ghost()
                    .rounded_full()
                    .icon(icon(IconName::SkipBack, 18.0, theme.fg))
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.core.player.previous();
                        cx.notify();
                    })),
            )
            .child(play_button)
            .child(
                Button::new("player-next")
                    .ghost()
                    .rounded_full()
                    .icon(icon(IconName::SkipForward, 18.0, theme.fg))
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.core.player.next();
                        cx.notify();
                    })),
            );

        let time_left = if live { tr!("LIVE") } else { format_time(position) };
        let time_right = if live { String::new() } else { format_time(duration) };
        let progress = div()
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .child(div().w(px(38.0)).text_size(px(11.0)).text_color(theme.dim_fg).text_right().child(time_left))
            .child(
                div().flex_1().min_w_0().child(
                    Slider::new(&self.seek)
                        .horizontal()
                        .disabled(live || duration <= 0.0)
                        .w_full(),
                ),
            )
            .child(div().w(px(38.0)).text_size(px(11.0)).text_color(theme.dim_fg).child(time_right));

        let center = div().v_flex().items_center().gap_0p5().w(px(if narrow { 280.0 } else { 420.0 })).max_w_full().child(controls).child(progress);

        let volume_icon = if muted || volume <= 0.001 {
            IconName::VolumeX
        } else if volume < 0.5 {
            IconName::Volume1
        } else {
            IconName::Volume2
        };
        let mut right = div().flex().items_center().justify_end().gap_1().flex_1();
        if !narrow {
            right = right
                .child(
                    Button::new("player-mute")
                        .ghost()
                        .rounded_full()
                        .icon(icon(volume_icon, 17.0, theme.fg))
                        .on_click(cx.listener(|this, _, _window, cx| {
                            let muted = this.core.player.state().muted();
                            this.core.player.set_mute(!muted);
                            cx.notify();
                        })),
                )
                .child(div().w(px(84.0)).child(Slider::new(&self.volume).horizontal().w_full()));
        }
        right = right
            .child(
                Button::new("player-queue")
                    .ghost()
                    .rounded_full()
                    .selected(queue_open)
                    .icon(icon(IconName::ListMusic, 18.0, if queue_open { theme.accent_text } else { theme.fg }))
                    .tooltip(tr!("Queue"))
                    .on_click(cx.listener(|this, _, _window, cx| this.toggle_queue(cx))),
            )
            .child(
                Button::new("player-expand")
                    .ghost()
                    .rounded_full()
                    .icon(icon(if expanded { IconName::ChevronDown } else { IconName::ChevronUp }, 18.0, theme.fg))
                    .tooltip(if expanded { tr!("Close Player") } else { tr!("Open Player") })
                    .on_click(cx.listener(|this, _, _window, cx| this.toggle_expanded(cx))),
            );

        let _ = window;
        div()
            .h(px(PLAYER_BAR_HEIGHT))
            .w_full()
            .flex_none()
            .border_t_1()
            .border_color(theme.border)
            .when(theme.blur_active, |el| el.bg(theme.sidebar_bg.opacity(0.5)))
            .when(!theme.blur_active, |el| el.bg(theme.header_bg))
            .px(px(14.0))
            .flex()
            .items_center()
            .gap_3()
            .child(left)
            .child(center)
            .child(right)
    }

    fn render_compact(&mut self, theme: &theme::AppTheme, _window: &mut Window, cx: &mut Context<Self>) -> Div {
        let state = self.core.player.state();
        let track = self.core.player.current_track();
        let title = state.title();
        let artist = state.artist();
        let video_id = state.video_id();
        let thumb = state.thumbnail_url();
        let status = state.status();
        let duration = state.duration();
        let live = state.live();
        let position = if self.seeking { self.seeking_position } else { state.position() };
        let like = LikeStatus::parse(&state.like_status());
        let playing = status == PlaybackStatus::Playing;
        let cover_url = track.as_ref().and_then(|t| t.thumb.clone()).unwrap_or_else(|| thumb.clone());
        let cover_video = track.as_ref().map(|t| t.video_id.0.clone()).unwrap_or_else(|| video_id.clone());

        let mut bar = div()
            .w_full()
            .flex_none()
            .v_flex()
            .border_t_1()
            .border_color(theme.border)
            .when(theme.blur_active, |el| el.bg(theme.sidebar_bg.opacity(0.5)))
            .when(!theme.blur_active, |el| el.bg(theme.header_bg));
        if !live && duration > 0.0 {
            bar = bar.child(div().w_full().px(px(4.0)).child(Slider::new(&self.seek).horizontal().w_full()));
        }
        let row = div()
            .flex()
            .items_center()
            .gap_2()
            .px(px(10.0))
            .pb(px(8.0))
            .pt(px(2.0))
            .child(cover_art(&self.core.cover, &cover_url, &cover_video, 42.0, 6.0, theme.card_bg, theme.dim_fg))
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(theme.fg).truncate().child(title))
                    .child(div().text_size(px(12.0)).text_color(theme.dim_fg).truncate().child(artist)),
            )
            .child(
                Button::new("compact-like")
                    .ghost()
                    .rounded_full()
                    .icon(icon(like_icon(like), 17.0, like_color(like, theme)))
                    .on_click(cx.listener(|this, _, _window, cx| this.toggle_like(cx))),
            )
            .child(
                Button::new("compact-play")
                    .ghost()
                    .rounded_full()
                    .icon(icon(transport_icon(playing), 21.0, theme.fg))
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.core.player.toggle_play();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("compact-next")
                    .ghost()
                    .rounded_full()
                    .icon(icon(IconName::SkipForward, 19.0, theme.fg))
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.core.player.next();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("compact-queue")
                    .ghost()
                    .rounded_full()
                    .icon(icon(IconName::ListMusic, 18.0, theme.fg))
                    .on_click(cx.listener(|this, _, _window, cx| this.toggle_queue(cx))),
            )
            .child(
                Button::new("compact-expand")
                    .ghost()
                    .rounded_full()
                    .icon(icon(IconName::ChevronUp, 18.0, theme.fg))
                    .on_click(cx.listener(|this, _, _window, cx| this.toggle_expanded(cx))),
            );
        bar.child(row)
    }
}

impl Render for PlayerBar {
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
