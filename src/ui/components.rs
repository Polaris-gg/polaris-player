//! Small shared building blocks used by pages, the player bar and dialogs.

use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, WindowExt as _};
use gpui_kit::{div, prelude::*, px, ClickEvent, Div, ElementId, FontWeight, Hsla, IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window};

use crate::model::LikeStatus;
use crate::ui::theme::AppTheme;

pub const ROW_RADIUS: f32 = 12.0;
pub const CARD_RADIUS: f32 = 12.0;
pub const HEADER_HEIGHT: f32 = 52.0;
pub const PLAYER_BAR_HEIGHT: f32 = 72.0;

/// A plain Lucide icon at a fixed size and color.
pub fn icon(name: IconName, size: f32, color: Hsla) -> Icon {
    Icon::new(name).size(px(size)).text_color(color)
}

/// A ghost icon button with a tooltip. `Button` handles hover, focus and Enter/Space.
pub fn icon_button(
    id: impl Into<ElementId>,
    name: IconName,
    size: f32,
    color: Hsla,
    tooltip: Option<&str>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> Button {
    let button = Button::new(id).ghost().icon(icon(name, size, color)).on_click(on_click);
    match tooltip {
        Some(text) => button.tooltip(text),
        None => button,
    }
}

/// A larger circular icon button used by the transport bar.
pub fn round_icon_button(
    id: impl Into<ElementId>,
    name: IconName,
    glyph_size: f32,
    box_size: f32,
    bg: Hsla,
    fg: Hsla,
    tooltip: Option<&str>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> Button {
    let button = Button::new(id)
        .rounded_full()
        .ghost()
        .icon(icon(name, glyph_size, fg))
        .on_click(on_click);
    let _ = (box_size, bg);
    match tooltip {
        Some(text) => button.tooltip(text),
        None => button,
    }
}

/// The filled pill button ("Play", "Sign in", ...).
pub fn pill_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    leading_icon: Option<IconName>,
    theme: &AppTheme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> Button {
    let mut button = Button::new(id).primary().rounded_full().label(label);
    if let Some(name) = leading_icon {
        button = button.icon(icon(name, 16.0, theme.accent_fg));
    }
    button.on_click(on_click)
}

/// A secondary pill button ("Shuffle", "Radio", ...).
pub fn secondary_pill(
    id: impl Into<ElementId>,
    label: Option<impl Into<SharedString>>,
    leading_icon: Option<IconName>,
    theme: &AppTheme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> Button {
    let mut button = Button::new(id).secondary().rounded_full();
    if let Some(label) = label {
        button = button.label(label);
    }
    if let Some(name) = leading_icon {
        button = button.icon(icon(name, 16.0, theme.fg));
    }
    button.on_click(on_click)
}

/// A destructive pill button.
pub fn danger_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    theme: &AppTheme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> Button {
    Button::new(id)
        .danger()
        .rounded_full()
        .label(label)
        .text_color(theme.danger_fg)
        .on_click(on_click)
}

/// A rotating loader in the theme accent.
pub fn spinner(theme: &AppTheme) -> Spinner {
    Spinner::new().color(theme.accent)
}

/// Section heading ("Quick picks", "From your library", ...).
pub fn section_title(text: impl Into<SharedString>, theme: &AppTheme) -> Div {
    div()
        .text_size(px(18.0))
        .font_weight(FontWeight::BOLD)
        .text_color(theme.fg)
        .child(text.into())
}

/// Muted secondary line.
pub fn muted(text: impl Into<SharedString>, size: f32, theme: &AppTheme) -> Div {
    div().text_size(px(size)).text_color(theme.dim_fg).child(text.into())
}

/// The small "E" explicit badge.
pub fn explicit_badge(theme: &AppTheme) -> Div {
    div()
        .flex_none()
        .size(px(16.0))
        .rounded(px(2.0))
        .bg(theme.fg.opacity(0.15))
        .text_color(theme.dim_fg)
        .text_size(px(10.0))
        .font_weight(FontWeight::BOLD)
        .flex()
        .items_center()
        .justify_center()
        .child("E")
}

/// Heart / thumbs icon for a like status.
pub fn like_icon(status: LikeStatus) -> IconName {
    match status {
        LikeStatus::Like => IconName::Heart,
        LikeStatus::Dislike => IconName::ThumbsDown,
        LikeStatus::Indifferent => IconName::Heart,
    }
}

pub fn like_color(status: LikeStatus, theme: &AppTheme) -> Hsla {
    match status {
        LikeStatus::Like => theme.accent_text,
        LikeStatus::Dislike => theme.accent_text,
        LikeStatus::Indifferent => theme.dim_fg,
    }
}

/// Play/pause indicator icon for a transport button.
pub fn transport_icon(playing: bool) -> IconName {
    if playing {
        IconName::Pause
    } else {
        IconName::Play
    }
}

/// A centered empty/status screen used by pages (offline, errors, no results).
pub fn status_block(leading_icon: IconName, title: impl Into<SharedString>, description: impl Into<SharedString>, theme: &AppTheme, action: Option<gpui_kit::AnyElement>) -> Div {
    let mut block = div()
        .v_flex()
        .items_center()
        .justify_center()
        .gap_3()
        .py(px(64.0))
        .px(px(24.0))
        .text_center()
        .child(icon(leading_icon, 56.0, theme.dim_fg))
        .child(
            div()
                .text_size(px(20.0))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.fg)
                .child(title.into()),
        )
        .child(div().max_w(px(420.0)).text_size(px(14.0)).text_color(theme.dim_fg).child(description.into()));
    if let Some(action) = action {
        block = block.child(action);
    }
    block
}

/// A thin horizontal divider in the current border color.
pub fn hairline(theme: &AppTheme) -> Div {
    div().w_full().h(px(1.0)).flex_none().bg(theme.border)
}

/// A pill-shaped chip used for categories, filter rows and tags.
pub fn chip(label: impl Into<SharedString>, theme: &AppTheme) -> Div {
    div()
        .px(px(14.0))
        .py(px(6.0))
        .rounded_full()
        .bg(theme.card_bg)
        .text_size(px(13.0))
        .text_color(theme.fg)
        .child(label.into())
}

/// A clickable card/row surface with hover highlighting.
pub fn hover_surface(id: impl Into<ElementId>, theme: &AppTheme) -> gpui_kit::Stateful<Div> {
    let hover = theme.hover;
    let selected = theme.selected;
    div()
        .id(id)
        .rounded(px(ROW_RADIUS))
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .active(move |style| style.bg(selected))
}
