//! Mixtapes colour system for GPUI.
//!
//! Mirrors the Adwaita palette the GTK app used: the same dark/light surface
//! tokens, optional cover-derived dynamic accent, optional accent-tinted
//! surfaces, and a blurred cover backdrop. The values also feed gpui-component's
//! `Theme` so its widgets blend in.

use std::sync::Arc;

use gpui::{px, App, Hsla, Image, Rgba};
use gpui_kit::component::{ActiveTheme as _, Theme as ComponentTheme, ThemeMode};
use gpui_kit::{rgb, Global};

use crate::ui::color_utils::{self as color, Rgb};

#[derive(Clone)]
pub struct AppTheme {
    pub dark: bool,
    /// Plain window background behind the chrome and pages.
    pub window_bg: Hsla,
    /// Main content surface.
    pub view_bg: Hsla,
    pub header_bg: Hsla,
    pub sidebar_bg: Hsla,
    pub card_bg: Hsla,
    pub card_hover: Hsla,
    pub popover_bg: Hsla,
    pub fg: Hsla,
    pub dim_fg: Hsla,
    pub border: Hsla,
    /// Solid accent for filled controls (buttons, switches, progress).
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_fg: Hsla,
    /// Standalone accent for links and highlighted text.
    pub accent_text: Hsla,
    pub danger: Hsla,
    pub danger_fg: Hsla,
    pub warning: Hsla,
    pub success: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    /// Background of the row that is playing.
    pub playing_bg: Hsla,
    pub playing_fg: Hsla,
    pub ring: Hsla,
    /// Blurred cover image when the blurred background pref is on and ready.
    pub blurred: Option<Arc<Image>>,
    /// Whether panels should be translucent over the blurred backdrop.
    pub blur_active: bool,
    /// Whether surfaces carry the dynamic accent tint.
    pub tinted: bool,
}

#[derive(Clone)]
pub struct AppThemeGlobal(pub AppTheme);

impl Global for AppThemeGlobal {}

/// The current theme. Cheap to clone (a handful of colors and an Arc).
pub fn theme(cx: &App) -> AppTheme {
    cx.global::<AppThemeGlobal>().0.clone()
}

/// Global theme for a window context.
pub fn theme_for<T>(cx: &gpui_kit::Context<'_, T>) -> AppTheme {
    cx.global::<AppThemeGlobal>().0.clone()
}

fn rgba_hex(rgb: Rgb) -> u32 {
    let byte = |c: f64| (c.clamp(0.0, 1.0) * 255.0).round() as u32;
    (byte(rgb.0) << 16) | (byte(rgb.1) << 8) | byte(rgb.2)
}

fn hsla(rgb: Rgb, alpha: f32) -> Hsla {
    Hsla::from(rgb(rgba_hex(rgb))).alpha(alpha)
}

fn hex(v: &str) -> Rgb {
    color::from_hex(v).unwrap_or((0.0, 0.0, 0.0))
}

const WHITE: Rgb = (1.0, 1.0, 1.0);
const BLACK: Rgb = (0.0, 0.0, 0.0);
const DARK_ACCENT: &str = "#3584e4";
const LIGHT_ACCENT: &str = "#3584e4";
/// Adwaita's standalone blue for text/links on dark and light surfaces.
const DARK_ACCENT_STANDALONE: &str = "#78aeed";
const LIGHT_ACCENT_STANDALONE: &str = "#1c71d8";

impl AppTheme {
    /// Build a theme from the colour scheme, an optional cover accent and an
    /// optional blurred backdrop. `accent` is already filtered by the caller
    /// (`dynamic_accent` pref and a cover colour that passed `pick_accent`).
    pub fn build(dark: bool, accent: Option<Rgb>, blurred: Option<Arc<Image>>, blur_active: bool, tinted: bool) -> Self {
        let base = |d: &str, l: &str| hex(if dark { d } else { l });

        let default_solid = base(DARK_ACCENT, LIGHT_ACCENT);
        let default_standalone = base(DARK_ACCENT_STANDALONE, LIGHT_ACCENT_STANDALONE);
        let view_base = base("#1e1e20", "#ffffff");

        let (solid, standalone) = match accent {
            Some(a) => {
                let solid = color::clamp_lightness(a, 0.45, 0.85);
                // Keep the filled accent readable against the window edge.
                let solid = color::ensure_contrast(solid, base("#242424", "#fafafa"), 3.0);
                let view_bg = color::mix(view_base, solid, if dark { 0.10 } else { 0.12 });
                let standalone = color::ensure_contrast(solid, view_bg, color::WCAG_AAA);
                (solid, standalone)
            }
            None => (default_solid, default_standalone),
        };
        let accent_fg = color::best_foreground(solid, 3.5);

        let window_base = base("#222226", "#fafafb");
        let view_base = base("#1e1e20", "#ffffff");
        let header_base = base("#2e2e32", "#ffffff");
        let sidebar_base = base("#2a2a2e", "#ebebed");
        let popover_base = base("#38383c", "#ffffff");

        let tinted = tinted && accent.is_some();
        let mix_amount = if dark { 0.10 } else { 0.12 };
        let surface = |base: Rgb| if tinted { color::mix(base, solid, mix_amount) } else { base };

        let window_bg = surface(window_base);
        let view_bg = surface(view_base);
        let header_bg = surface(header_base);
        let sidebar_bg = surface(sidebar_base);
        let popover_bg = surface(popover_base);

        let fg = if dark { WHITE } else { (0.0, 0.0, 0.0) };
        let dim = if dark { (0.72, 0.72, 0.74) } else { (0.34, 0.34, 0.37) };
        let border = if dark { (1.0, 1.0, 1.0) } else { (0.0, 0.0, 0.0) };

        let playing_row = color::mix(view_bg, solid, 0.18);
        let playing_fg = color::ensure_contrast(standalone, playing_row, color::WCAG_AAA);

        let (danger, warning, success) = if dark {
            (hex("#e01b24"), hex("#f5c211"), hex("#2ec27e"))
        } else {
            (hex("#c30000"), hex("#e5a50a"), hex("#26a269"))
        };

        Self {
            dark,
            window_bg: hsla(window_bg, 1.0),
            view_bg: hsla(view_bg, 1.0),
            header_bg: hsla(header_bg, if blur_active { 0.0 } else { 1.0 }),
            sidebar_bg: hsla(sidebar_bg, if blur_active { 0.35 } else { 1.0 }),
            card_bg: if dark { hsla((1.0, 1.0, 1.0), 0.08) } else { hsla((0.0, 0.0, 0.0), 0.045) },
            card_hover: if dark { hsla((1.0, 1.0, 1.0), 0.13) } else { hsla((0.0, 0.0, 0.0), 0.075) },
            popover_bg: hsla(popover_bg, 1.0),
            fg: hsla(fg, if dark { 1.0 } else { 0.82 }),
            dim_fg: hsla(dim, if dark { 0.78 } else { 0.78 }),
            border: hsla(border, if dark { 0.11 } else { 0.10 }),
            accent: hsla(solid, 1.0),
            accent_hover: hsla(color::mix(solid, if dark { WHITE } else { BLACK }, 0.12), 1.0),
            accent_fg: hsla(accent_fg, 1.0),
            accent_text: hsla(standalone, 1.0),
            danger: hsla(danger, 1.0),
            danger_fg: hsla((1.0, 1.0, 1.0), 1.0),
            warning: hsla(warning, 1.0),
            success: hsla(success, 1.0),
            hover: if dark { hsla((1.0, 1.0, 1.0), 0.07) } else { hsla((0.0, 0.0, 0.0), 0.05) },
            selected: hsla(solid, 0.24),
            playing_bg: hsla(playing_row, 0.85),
            playing_fg: hsla(playing_fg, 1.0),
            ring: hsla(standalone, 0.9),
            blurred,
            blur_active: blur_active && blurred.is_some(),
            tinted,
        }
    }

    /// Publish the theme globally and sync gpui-component's palette.
    pub fn install(&self, cx: &mut App) {
        cx.set_global(AppThemeGlobal(self.clone()));

        let mode = if self.dark { ThemeMode::Dark } else { ThemeMode::Light };
        if cx.theme().mode != mode {
            ComponentTheme::change(mode, None, cx);
        }
        let colors = self.clone();
        ComponentTheme::update(cx, move |t| {
            t.font_family = "Adwaita Sans".into();
            t.mono_font_family = "Adwaita Mono".into();
            t.font_size = px(15.);
            t.radius = px(10.);
            t.radius_lg = px(12.);
            t.colors.background = colors.window_bg;
            t.colors.foreground = colors.fg;
            t.colors.border = colors.border;
            t.colors.input = colors.view_bg;
            t.colors.primary = colors.accent;
            t.colors.primary_hover = colors.accent_hover;
            t.colors.primary_active = colors.accent_hover;
            t.colors.primary_foreground = colors.accent_fg;
            t.colors.accent = colors.accent;
            t.colors.accent_foreground = colors.accent_fg;
            t.colors.button = colors.card_bg;
            t.colors.button_hover = colors.card_hover;
            t.colors.button_active = colors.card_hover;
            t.colors.button_foreground = colors.fg;
            t.colors.secondary = colors.card_bg;
            t.colors.secondary_hover = colors.card_hover;
            t.colors.secondary_active = colors.card_hover;
            t.colors.secondary_foreground = colors.fg;
            t.colors.muted = colors.card_bg;
            t.colors.muted_foreground = colors.dim_fg;
            t.colors.popover = colors.popover_bg;
            t.colors.popover_foreground = colors.fg;
            t.colors.sidebar = colors.sidebar_bg;
            t.colors.sidebar_foreground = colors.fg;
            t.colors.sidebar_accent = colors.selected;
            t.colors.sidebar_accent_foreground = colors.fg;
            t.colors.sidebar_border = colors.border;
            t.colors.list = colors.view_bg;
            t.colors.list_hover = colors.hover;
            t.colors.list_active = colors.selected;
            t.colors.list_active_foreground = colors.fg;
            t.colors.list_even = colors.view_bg;
            t.colors.danger = colors.danger;
            t.colors.danger_foreground = colors.danger_fg;
            t.colors.button_danger = colors.danger;
            t.colors.button_danger_hover = colors.danger;
            t.colors.button_danger_foreground = colors.danger_fg;
            t.colors.ring = colors.ring;
            t.colors.link = colors.accent_text;
            t.colors.link_hover = colors.accent_text;
            t.colors.link_active = colors.accent_text;
            t.colors.title_bar = colors.header_bg;
            t.colors.title_bar_border = colors.border;
            t.colors.title_bar_foreground = colors.fg;
            t.colors.switch = colors.accent;
            t.colors.switch_thumb = colors.accent_fg;
            t.colors.slider_bar = colors.accent;
            t.colors.slider_thumb = colors.accent_fg;
            t.colors.scrollbar_thumb = colors.dim_fg;
            t.colors.scrollbar_thumb_hover = colors.fg;
            t.colors.selection = colors.selected;
            t.colors.overlay = gpui::hsla(0.0, 0.0, 0.0, 0.45);
        });
    }
}

/// Convert a gpui `Rgba` helper for callers that already have one.
pub fn rgba_to_hsla(c: Rgba) -> Hsla {
    c.into()
}
