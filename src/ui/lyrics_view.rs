//! The now-playing lyrics column.
//!
//! Follows the playing track through `core.hub`, fetches lyrics with the
//! backend lyrics service, highlights the active line from the player
//! position, and renders whatever second line the lyrics preferences ask for.
//! A single reusable entity, hosted by the desktop cover view and the expanded
//! player.

use gpui_kit::component::StyledExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::CoreRef;
use crate::lyrics::TrackQuery;
use crate::lyrics::model::{LyricLine, LyricPart, LyricsResult};
use crate::state::PlayerEvent;
use crate::ui::components::{icon_button, muted, spinner, status_block};
use crate::ui::theme::theme_for;

const INTERLUDE_MIN_S: f64 = 5.0;
const INTERLUDE_END_EARLY_S: f64 = 0.25;

/// One visible row of the lyrics column: a lyric line or an instrumental gap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Line(usize),
    Interlude(usize),
}

/// A reusable lyrics view entity.
pub struct LyricsView {
    core: CoreRef,
    video_id: Option<String>,
    result: Option<LyricsResult>,
    loading: bool,
    /// Bumped on every track change and refresh so stale fetches are dropped.
    generation: u64,
    active_idx: Option<usize>,
    compact: bool,
    scroll_handle: ScrollHandle,
    _hub_sub: Subscription,
}

impl LyricsView {
    pub fn new(core: CoreRef, cx: &mut Context<Self>) -> Self {
        let hub = core.hub.clone();
        let sub = cx.subscribe(&hub, |this: &mut Self, _hub, event: &PlayerEvent, cx| {
            this.on_player_event(event, cx);
        });
        let mut view = Self {
            core,
            video_id: None,
            result: None,
            loading: false,
            generation: 0,
            active_idx: None,
            compact: false,
            scroll_handle: ScrollHandle::new(),
            _hub_sub: sub,
        };
        if !view.core.player.state().video_id().is_empty() {
            view.reload_current(cx);
        }
        view
    }

    /// Compact hosts use slightly smaller type and tighter spacing.
    pub fn set_compact(&mut self, compact: bool, cx: &mut Context<Self>) {
        if self.compact != compact {
            self.compact = compact;
            cx.notify();
        }
    }

    /// Re-fetch the current track's lyrics, ignoring the cached result.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(video_id) = self.video_id.clone() {
            self.core.lyrics.cache().invalidate(&video_id);
        }
        self.reload_current(cx);
    }

    fn on_player_event(&mut self, event: &PlayerEvent, cx: &mut Context<Self>) {
        match event {
            PlayerEvent::Track => {
                let video_id = self.core.player.state().video_id();
                let current = self.video_id.clone().unwrap_or_default();
                if video_id != current {
                    if video_id.is_empty() {
                        self.generation = self.generation.wrapping_add(1);
                        self.video_id = None;
                        self.result = None;
                        self.loading = false;
                        self.active_idx = None;
                        cx.notify();
                    } else {
                        self.reload_current(cx);
                    }
                }
            }
            PlayerEvent::Position | PlayerEvent::Seeked(_) => {
                let previous = self.active_idx;
                self.update_active();
                if self.active_idx != previous {
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn track_query(&self, video_id: &str) -> TrackQuery {
        let track = self
            .core
            .player
            .current_track()
            .filter(|track| track.video_id.0 == video_id);
        let title = track.as_ref().map(|track| track.title.clone());
        let artist = track.as_ref().map(|track| track.artist.clone());
        let duration = track
            .as_ref()
            .and_then(|track| track.duration_seconds)
            .or_else(|| {
                let live = self.core.player.state().duration();
                (live > 0.0).then_some(live as u32)
            })
            .filter(|duration| *duration > 0);
        TrackQuery::new(video_id, title.as_deref(), artist.as_deref(), duration)
    }

    fn reload_current(&mut self, cx: &mut Context<Self>) {
        let video_id = self.core.player.state().video_id();
        if video_id.is_empty() {
            self.generation = self.generation.wrapping_add(1);
            self.video_id = None;
            self.result = None;
            self.loading = false;
            self.active_idx = None;
            cx.notify();
            return;
        }
        self.video_id = Some(video_id.clone());
        self.result = None;
        self.active_idx = None;
        self.loading = true;
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let query = self.track_query(&video_id);
        let lyrics = self.core.lyrics.clone();
        let online = self.core.online.is_online();
        let handle = self.core.net.spawn(async move {
            if online {
                lyrics.get_lyrics(&query).await
            } else {
                lyrics.cached_lyrics(&query).await
            }
        });
        cx.spawn(async move |this, cx| {
            let result = handle.await.ok().flatten();
            let _ = this.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                view.loading = false;
                view.result = result.filter(|result| !result.lines.is_empty());
                view.update_active();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn update_active(&mut self) {
        let new_active = match &self.result {
            Some(result) if result.synced => {
                let video_id = self.video_id.as_deref().unwrap_or_default();
                let offset = self.core.lyrics.offsets().get(video_id, &result.source);
                let position = self.core.player.state().position() + offset;
                active_line_at(&result.lines, position)
            }
            _ => None,
        };
        if new_active == self.active_idx {
            return;
        }
        self.active_idx = new_active;
        if let Some(line_idx) = new_active {
            let row = self.result.as_ref().and_then(|result| {
                let rows = build_rows(&result.lines);
                rows.iter().position(|row| *row == Row::Line(line_idx))
            });
            if let Some(row) = row {
                self.scroll_handle.scroll_to_item(row);
            }
        }
    }

    fn render_lyrics(
        &self,
        result: &LyricsResult,
        position: f64,
        base_size: f32,
        active_scale: f32,
        second_line_mode: &str,
        effects: &str,
        sweep: bool,
        compact: bool,
        theme: &crate::ui::theme::AppTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = build_rows(&result.lines);
        let interludes = find_interludes(&result.lines);
        let active_interlude = interludes
            .iter()
            .position(|(start, end)| position >= *start && position <= *end);
        let word_effects = effects != "off";
        let line_click_enabled = result.synced;

        let elements = rows.into_iter().enumerate().map(|(row_ix, row)| match row {
            Row::Interlude(interlude_ix) => {
                let (start, _end) = interludes.get(interlude_ix).copied().unwrap_or((0.0, 0.0));
                let active = active_interlude == Some(interlude_ix);
                let color = if active {
                    theme.accent_text
                } else {
                    theme.dim_fg.opacity(0.7)
                };
                let dots = div()
                    .h_flex()
                    .items_center()
                    .justify_center()
                    .gap(px(if compact { 5.0 } else { 7.0 }))
                    .children((0..3).map(|_| {
                        div()
                            .size(px(if active { 8.0 } else { 6.0 }))
                            .rounded_full()
                            .bg(color)
                            .into_any_element()
                    }));
                let mut el = div()
                    .id(("lyrics-interlude", row_ix))
                    .w_full()
                    .min_h(px(if compact { 34.0 } else { 44.0 }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .py(px(if compact { 4.0 } else { 8.0 }))
                    .child(dots);
                if line_click_enabled && !start.is_nan() {
                    el = el.cursor_pointer().on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.core.player.seek(start);
                            cx.notify();
                        },
                    ));
                }
                el.into_any_element()
            }
            Row::Line(line_idx) => {
                let Some(line) = result.lines.get(line_idx) else {
                    return div().into_any_element();
                };
                let active = self.active_idx == Some(line_idx);
                let color = if active {
                    theme.accent_text
                } else {
                    theme.fg.opacity(0.62)
                };
                let font_size = base_size * if active { active_scale } else { 1.0 };
                let align_end = line.opposite_voice();

                let uses_parts = active && word_effects;
                let parts: Vec<LyricPart> = if uses_parts {
                    sweep_parts(line, line_idx, &result.lines, sweep)
                } else {
                    Vec::new()
                };

                let text_el: AnyElement = if uses_parts && !parts.is_empty() {
                    let words = parts.into_iter().map(|part| {
                        let passed = part.start.is_none_or(|start| position >= start);
                        let word_color = if passed {
                            theme.accent_text
                        } else if effects == "full" {
                            theme.fg.opacity(0.30)
                        } else {
                            theme.fg.opacity(0.46)
                        };
                        let mut text = part.text;
                        if part.space_after {
                            text.push(' ');
                        }
                        div()
                            .text_size(px(font_size))
                            .line_height(px(font_size * 1.32))
                            .text_color(word_color)
                            .child(text)
                            .into_any_element()
                    });
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_center()
                        .items_center()
                        .children(words)
                        .into_any_element()
                } else {
                    div()
                        .text_size(px(font_size))
                        .line_height(px(font_size * 1.32))
                        .text_color(color)
                        .text_center()
                        .child(line.text.clone())
                        .into_any_element()
                };

                let second_line = second_line_for(line, second_line_mode);
                let mut content = div()
                    .v_flex()
                    .items_center()
                    .justify_center()
                    .gap(px(2.0))
                    .w_full()
                    .when(align_end, |el| el.items_end())
                    .child(text_el);
                if let Some(second) = second_line {
                    content = content.child(
                        div()
                            .text_size(px((font_size * 0.56).max(11.0)))
                            .line_height(px((font_size * 0.76).max(14.0)))
                            .text_color(if active {
                                theme.dim_fg
                            } else {
                                theme.dim_fg.opacity(0.72)
                            })
                            .text_center()
                            .child(second.to_owned()),
                    );
                }

                let mut row_el = div()
                    .id(("lyric-line", row_ix))
                    .w_full()
                    .max_w(px(820.0))
                    .px(px(if compact { 10.0 } else { 16.0 }))
                    .py(px(if compact { 5.0 } else { 8.0 }))
                    .rounded(px(12.0))
                    .bg(if active && !compact {
                        theme.playing_bg.opacity(0.45)
                    } else {
                        theme.playing_bg.opacity(0.0)
                    })
                    .child(content);
                if result.synced {
                    if let Some(start) = line.start {
                        row_el = row_el.cursor_pointer().on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                this.core.player.seek(start);
                                cx.notify();
                            },
                        ));
                    }
                }
                row_el.into_any_element()
            }
        });

        div()
            .id("lyrics-scroll")
            .v_flex()
            .items_center()
            .w_full()
            .flex_1()
            .min_h_0()
            .gap(px(if compact { 2.0 } else { 4.0 }))
            .px(px(if compact { 10.0 } else { 20.0 }))
            .pt(px(if compact { 96.0 } else { 150.0 }))
            .pb(px(if compact { 120.0 } else { 190.0 }))
            .overflow_y_scroll()
            .track_scroll(&self.scroll_handle)
            .children(elements)
            .into_any_element()
    }
}

impl Render for LyricsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme_for(cx);
        let prefs = self.core.lyrics.prefs();
        let second_line_mode = prefs.second_line_mode();
        let effects = prefs.effects_level();
        let sweep = prefs.line_sweep();
        let font_scale = prefs.font_scale() as f32;
        let active_scale = prefs.active_scale() as f32;
        let base_size = (if self.compact { 20.0 } else { 26.0 }) * font_scale;

        let video_id = self.core.player.state().video_id();
        let has_track = !video_id.is_empty() || self.video_id.is_some();
        let offset = self
            .video_id
            .as_deref()
            .zip(self.result.as_ref())
            .map(|(video_id, result)| self.core.lyrics.offsets().get(video_id, &result.source))
            .unwrap_or(0.0);
        let position = self.core.player.state().position() + offset;

        let source_line = match &self.result {
            Some(result) => {
                let timing = if result.is_word_level() {
                    "Word by word"
                } else if result.synced {
                    "Line by line"
                } else {
                    "No timing"
                };
                Some(format!("{} · {}", result.source, timing))
            }
            None if self.loading => Some("Searching…".to_owned()),
            None => None,
        };

        let header = div()
            .flex_none()
            .h_flex()
            .justify_between()
            .items_center()
            .px(px(if self.compact { 12.0 } else { 20.0 }))
            .pt(px(10.0))
            .pb(px(6.0))
            .gap_2()
            .child(div().h_flex().items_center().gap_2().min_w_0().when_some(
                source_line,
                |el, text| {
                    el.child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.dim_fg)
                            .truncate()
                            .child(text),
                    )
                },
            ))
            .when(has_track, |el| {
                el.child(icon_button(
                    "lyrics-refresh",
                    IconName::RefreshCw,
                    15.0,
                    theme.dim_fg,
                    Some("Refresh lyrics"),
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.refresh(cx);
                    }),
                ))
            });

        let body: AnyElement = if !has_track {
            div()
                .flex()
                .items_center()
                .justify_center()
                .size_full()
                .child(status_block(
                    IconName::Captions,
                    "Not playing",
                    "Play a song to see lyrics.",
                    &theme,
                    None,
                ))
                .into_any_element()
        } else if self.loading {
            div()
                .v_flex()
                .items_center()
                .justify_center()
                .gap_3()
                .size_full()
                .child(spinner(&theme))
                .child(muted("Loading lyrics…", 13.0, &theme))
                .into_any_element()
        } else if let Some(result) = &self.result {
            if result.lines.is_empty() {
                no_lyrics_block(&theme)
            } else {
                self.render_lyrics(
                    result,
                    position,
                    base_size,
                    active_scale,
                    &second_line_mode,
                    &effects,
                    sweep,
                    self.compact,
                    &theme,
                    cx,
                )
            }
        } else {
            no_lyrics_block(&theme)
        };

        div()
            .v_flex()
            .size_full()
            .min_h_0()
            .w_full()
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(body),
            )
    }
}

fn no_lyrics_block(theme: &crate::ui::theme::AppTheme) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .size_full()
        .child(status_block(
            IconName::Captions,
            "No lyrics found",
            "Nothing matched automatically. Try refreshing, or check back later.",
            theme,
            None,
        ))
        .into_any_element()
}

// -- pure helpers -------------------------------------------------------------

fn active_line_at(lines: &[LyricLine], position: f64) -> Option<usize> {
    let mut active = None;
    for (index, line) in lines.iter().enumerate() {
        if line.text.trim().is_empty() {
            continue;
        }
        let Some(start) = line.start else {
            continue;
        };
        if start <= position + 0.001 {
            active = Some(index);
        } else {
            break;
        }
    }
    active
}

fn find_interludes(lines: &[LyricLine]) -> Vec<(f64, f64)> {
    let timed: Vec<(usize, &LyricLine, f64)> = lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| line.start.map(|start| (index, line, start)))
        .collect();
    let sung: Vec<&(usize, &LyricLine, f64)> = timed
        .iter()
        .filter(|(_, line, _)| !line.text.trim().is_empty())
        .collect();
    let Some(first) = sung.first() else {
        return Vec::new();
    };

    let mut out = Vec::new();
    if first.2 >= INTERLUDE_MIN_S {
        out.push((0.0, first.2 - INTERLUDE_END_EARLY_S));
    }
    for pair in sung.windows(2) {
        let (index_a, line_a, _) = pair[0];
        let gap_end = pair[1].2;
        let gap_start = line_a.end.or_else(|| {
            timed
                .iter()
                .find(|(index, line, _)| index > index_a && line.text.trim().is_empty())
                .map(|(_, _, start)| *start)
        });
        let Some(gap_start) = gap_start else {
            continue;
        };
        if gap_end - gap_start >= INTERLUDE_MIN_S {
            out.push((gap_start, (gap_end - INTERLUDE_END_EARLY_S).max(gap_start)));
        }
    }
    out
}

fn build_rows(lines: &[LyricLine]) -> Vec<Row> {
    let interludes = find_interludes(lines);
    let mut rows = Vec::new();
    let mut next_interlude = 0usize;
    for (index, line) in lines.iter().enumerate() {
        if let Some(start) = line.start {
            while next_interlude < interludes.len() && interludes[next_interlude].0 < start {
                rows.push(Row::Interlude(next_interlude));
                next_interlude += 1;
            }
        }
        if !line.text.trim().is_empty() {
            rows.push(Row::Line(index));
        }
    }
    while next_interlude < interludes.len() {
        rows.push(Row::Interlude(next_interlude));
        next_interlude += 1;
    }
    rows
}

fn is_non_latin(text: &str) -> bool {
    text.chars().any(|ch| {
        matches!(
            ch as u32,
            0x0400..=0x04FF
                | 0x0590..=0x05FF
                | 0x0600..=0x06FF
                | 0x0E00..=0x0E7F
                | 0x3040..=0x30FF
                | 0x3400..=0x4DBF
                | 0x4E00..=0x9FFF
                | 0xAC00..=0xD7AF
        )
    })
}

/// The second line under a lyric line according to the `lyrics_second_line` pref.
fn second_line_for<'a>(line: &'a LyricLine, mode: &str) -> Option<&'a str> {
    let clean = |value: &'a Option<String>| {
        value
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    let roman = clean(&line.romanization);
    let translation = clean(&line.translation).filter(|text| *text != line.text.trim());
    let background = clean(&line.bg_text);
    match mode {
        "off" => None,
        "romanization" => roman,
        "translation" => translation,
        "background" => background,
        _ => match (roman, background) {
            (Some(roman), _) if is_non_latin(&line.text) => Some(roman),
            (_, Some(background)) => Some(background),
            _ => translation,
        },
    }
}

/// Timing for the end of a line whose provider only stamped its start.
fn sweep_end(line: &LyricLine, index: usize, lines: &[LyricLine], synced: bool) -> Option<f64> {
    if let Some(end) = line.end {
        if line.start.is_none_or(|start| end > start) {
            return Some(end);
        }
    }
    let start = line.start?;
    let next = lines[index + 1..].iter().find_map(|next| {
        next.start
            .filter(|next_start| *next_start > start && !next.text.trim().is_empty())
    });
    let end = match (next, synced) {
        (Some(next), _) => next.min(line.end.unwrap_or(next)),
        (None, true) => start + 4.0,
        (None, false) => return None,
    };
    Some(end.max(start + 0.35))
}

/// Word parts for an active line: the provider's own word timing, or word
/// timing synthesized evenly across a line-synced line when the sweep pref is on.
fn sweep_parts(line: &LyricLine, index: usize, lines: &[LyricLine], sweep: bool) -> Vec<LyricPart> {
    let timed: Vec<LyricPart> = line
        .parts
        .iter()
        .filter(|part| !part.text.is_empty() && part.start.is_some())
        .cloned()
        .collect();
    if !timed.is_empty() {
        return timed;
    }
    if !sweep {
        return Vec::new();
    }
    let Some(start) = line.start else {
        return Vec::new();
    };
    let Some(end) = sweep_end(line, index, lines, true) else {
        return Vec::new();
    };
    synthesize_parts(&line.text, start, end)
}

fn synthesize_parts(text: &str, start: f64, end: f64) -> Vec<LyricPart> {
    let tokens: Vec<(String, bool)> = split_tokens(text);
    if tokens.len() < 2 || end <= start {
        return Vec::new();
    }
    let total = tokens
        .iter()
        .map(|(token, _)| token.chars().count().max(1))
        .sum::<usize>() as f64;
    let mut cursor = start;
    tokens
        .into_iter()
        .map(|(text, space_after)| {
            let share = (end - start) * (text.chars().count().max(1) as f64 / total);
            let part_start = cursor;
            cursor += share;
            LyricPart {
                start: Some(part_start),
                end: Some(cursor),
                text,
                space_after,
            }
        })
        .collect()
}

fn split_tokens(text: &str) -> Vec<(String, bool)> {
    let mut tokens: Vec<(String, bool)> = Vec::new();
    let mut buffer = String::new();
    let is_cjk = |ch: char| {
        matches!(
            ch as u32,
            0x1100..=0x11FF
                | 0x3040..=0x30FF
                | 0x3130..=0x318F
                | 0x3400..=0x4DBF
                | 0x4E00..=0x9FFF
                | 0xAC00..=0xD7AF
                | 0xF900..=0xFAFF
        )
    };
    let flush = |buffer: &mut String, tokens: &mut Vec<(String, bool)>| {
        if !buffer.is_empty() {
            tokens.push((std::mem::take(buffer), false));
        }
    };
    for ch in text.chars() {
        if ch.is_whitespace() {
            flush(&mut buffer, &mut tokens);
            if let Some(last) = tokens.last_mut() {
                last.1 = true;
            }
        } else if is_cjk(ch) {
            flush(&mut buffer, &mut tokens);
            tokens.push((ch.to_string(), false));
        } else {
            buffer.push(ch);
        }
    }
    flush(&mut buffer, &mut tokens);
    tokens
}
