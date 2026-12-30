//! Queue sidebar: header with shuffle/repeat/clear, virtualized row list with
//! click-to-play, remove, and drag-to-reorder.

use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Selectable as _, Sizable as _};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::CoreRef;
use crate::model::{PlaybackStatus, RepeatMode};
use crate::state::PlayerEvent;
use crate::ui::components::*;
use crate::ui::cover::cover_art;
use crate::ui::root::AppRoot;
use crate::ui::theme;
use crate::ui::{format_total_duration, format_track_time};

#[derive(Clone)]
struct QueueDrag {
    from: usize,
    title: SharedString,
}

struct QueueDragPreview {
    title: SharedString,
}

impl Render for QueueDragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::theme(cx);
        div()
            .px(px(12.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .bg(theme.popover_bg)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .text_size(px(13.0))
            .text_color(theme.fg)
            .child(self.title.clone())
    }
}

pub struct QueuePanel {
    the_core: CoreRef,
    root: Entity<AppRoot>,
    _subs: Vec<Subscription>,
}

impl QueuePanel {
    pub fn new(core: CoreRef, root: Entity<AppRoot>, cx: &mut Context<Self>) -> Self {
        let mut subs = Vec::new();
        subs.push(cx.subscribe(&core.hub, |_this, _hub, _event: &PlayerEvent, cx| {
            cx.notify();
        }));
        Self { the_core: core, root, _subs: subs }
    }

    fn cycle_repeat(&mut self, cx: &mut Context<Self>) {
        let next = match self.the_core.player.repeat_mode() {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::Track,
            RepeatMode::Track => RepeatMode::Off,
        };
        self.the_core.player.set_repeat(next);
        cx.notify();
    }

    fn clear_queue(&mut self, cx: &mut Context<Self>) {
        self.the_core.player.clear_queue();
        let root = self.root.clone();
        root.update(cx, |root, cx| root.show_queue(false, cx));
        cx.notify();
    }

    fn render_row(&self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::theme(cx);
        let tracks = self.the_core.player.queue_tracks();
        let Some(track) = tracks.get(index).cloned() else {
            return div().into_any_element();
        };
        let state = self.the_core.player.state();
        let playing = state.current_index() == index as i32;
        let paused = state.status() != PlaybackStatus::Playing;
        let cover_url = track.thumb.clone().unwrap_or_default();
        let video_id = track.video_id.0.clone();
        let duration = format_track_time(track.duration_seconds);
        let title_color = if playing { theme.playing_fg } else { theme.fg };
        let artist_color = if playing { theme.playing_fg.opacity(0.75) } else { theme.dim_fg };
        let drag = QueueDrag { from: index, title: track.title.clone().into() };
        let drop_theme = theme.clone();
        let _ = window;

        let mut row = div()
            .id(("queue-row", index))
            .h(px(54.0))
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .px(px(8.0))
            .rounded(px(10.0))
            .cursor_pointer()
            .when(playing, |s| s.bg(theme.playing_bg))
            .when(!playing, move |s| s.hover(move |h| h.bg(drop_theme.hover)))
            .on_click(cx.listener(move |this, _, _window, cx| {
                this.the_core.player.play_queue_index(index);
                cx.notify();
            }))
            .on_drop(cx.listener(move |this, drag: &QueueDrag, _window, cx| {
                if drag.from != index && this.the_core.player.move_queue_item(drag.from, index) {
                    cx.notify();
                }
            }))
            .can_drop(|dragged: &dyn std::any::Any, _, _| dragged.is::<QueueDrag>());

        let handle = div()
            .id(("queue-drag", index))
            .flex_none()
            .cursor_grab()
            .child(icon(IconName::GripVertical, 15.0, theme.dim_fg))
            .on_drag(drag, |drag: &QueueDrag, _position, _window, cx| {
                let title = drag.title.clone();
                cx.new(|_| QueueDragPreview { title })
            });
        row = row.child(handle);

        // Index or playing equalizer.
        let marker = if playing {
            div()
                .w(px(24.0))
                .flex_none()
                .flex()
                .items_end()
                .justify_center()
                .gap(px(2.0))
                .child(div().w(px(3.0)).h(px(if paused { 7.0 } else { 14.0 })).rounded_full().bg(theme.accent))
                .child(div().w(px(3.0)).h(px(if paused { 7.0 } else { 10.0 })).rounded_full().bg(theme.accent))
                .child(div().w(px(3.0)).h(px(if paused { 7.0 } else { 16.0 })).rounded_full().bg(theme.accent))
                .into_any_element()
        } else {
            div().w(px(24.0)).flex_none().flex().justify_center().text_size(px(12.0)).text_color(theme.dim_fg).child(format!("{}", index + 1)).into_any_element()
        };
        row = row
            .child(marker)
            .child(cover_art(&self.the_core.cover, &cover_url, &video_id, 38.0, 6.0, theme.card_bg, theme.dim_fg))
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(div().text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(title_color).truncate().child(track.title.clone()))
                    .child(div().text_size(px(12.0)).text_color(artist_color).truncate().child(track.artist.clone())),
            )
            .child(div().text_size(px(12.0)).text_color(if playing { artist_color } else { theme.dim_fg }).flex_none().child(duration))
            .child(
                Button::new(("queue-remove", index))
                    .ghost()
                    .rounded_full()
                    .icon(icon(IconName::X, 14.0, theme.dim_fg))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        cx.stop_propagation();
                        this.the_core.player.remove_from_queue(index);
                        cx.notify();
                    })),
            );
        row.into_any_element()
    }
}

impl Render for QueuePanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::theme(cx);
        let state = self.the_core.player.state();
        let count = self.the_core.player.queue_tracks().len();
        let duration = state.queue_duration();
        let source = state.queue_source_title();
        let shuffle = self.the_core.player.state().shuffle();
        let repeat = self.the_core.player.repeat_mode();

        let repeat_icon = match repeat {
            RepeatMode::Track => IconName::Repeat1,
            _ => IconName::Repeat,
        };
        let repeat_color = if repeat == RepeatMode::Off { theme.dim_fg } else { theme.accent_text };
        let shuffle_color = if shuffle { theme.accent_text } else { theme.dim_fg };

        let mut header = div()
            .flex_none()
            .h_flex()
            .gap_2()
            .px(px(12.0))
            .py(px(10.0))
            .border_b_1()
            .border_color(theme.border)
            .child(
                Button::new("queue-shuffle")
                    .ghost()
                    .rounded_full()
                    .selected(shuffle)
                    .icon(icon(IconName::Shuffle, 17.0, shuffle_color))
                    .tooltip(tr!("Shuffle"))
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.the_core.player.toggle_shuffle();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("queue-repeat")
                    .ghost()
                    .rounded_full()
                    .icon(icon(repeat_icon, 17.0, repeat_color))
                    .tooltip(tr!("Repeat"))
                    .on_click(cx.listener(|this, _, _window, cx| this.cycle_repeat(cx))),
            )
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.fg)
                            .truncate()
                            .child(if source.is_empty() { tr!("Queue") } else { source }),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.dim_fg)
                            .truncate()
                            .child(format!("{count} {} • {}", if count == 1 { tr!("track") } else { tr!("tracks") }, format_total_duration(duration))),
                    ),
            );
        if count > 0 {
            header = header.child(
                Button::new("queue-clear")
                    .secondary()
                    .small()
                    .rounded_full()
                    .label(tr!("Clear"))
                    .on_click(cx.listener(|this, _, _window, cx| this.clear_queue(cx))),
            );
        }

        let list = if count == 0 {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .p(px(24.0))
                .text_size(px(13.0))
                .text_color(theme.dim_fg)
                .child(tr!("The queue is empty"))
                .into_any_element()
        } else {
            uniform_list("queue-rows", count, cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                let mut rows = Vec::with_capacity(range.len());
                for index in range {
                    rows.push(this.render_row(index, window, cx));
                }
                rows
            }))
            .h_full()
            .into_any_element()
        };

        div()
            .v_flex()
            .size_full()
            .min_w_0()
            .child(header)
            .child(div().flex_1().min_h_0().w_full().child(list))
    }
}
