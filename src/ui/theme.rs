//! Polaris Player colour system for GPUI.
//!
//! Mirrors the Adwaita palette the GTK app used: the same dark/light surface
//! tokens, optional cover-derived dynamic accent, optional accent-tinted
//! surfaces, and a blurred cover backdrop. The values also feed gpui-component's
//! `Theme` so its widgets blend in.

use std::path::PathBuf;

use gpui_kit::{px, App, Hsla, Rgba};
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
    /// Blurred cover image file when the blurred background pref is on and ready.
    pub blurred: Option<PathBuf>,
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
    Hsla::from(gpui_kit::rgb(rgba_hex(rgb))).alpha(alpha)
}

fn hex(v: &str) -> Rgb {
    color::from_hex(v).unwrap_or((0.0, 0.0, 0.0))
}

const WHITE: Rgb = (1.0, 1.0, 1.0);
const BLACK: Rgb = (0.0, 0.0, 0.0);
const DARK_ACCENT: &str = "#00805a";
const LIGHT_ACCENT: &str = "#007955";
/// Polaris emerald for text/links and fills on dark and light surfaces.
const DARK_ACCENT_STANDALONE: &str = "#00d49c";
const LIGHT_ACCENT_STANDALONE: &str = "#007955";

impl AppTheme {
    /// Build a theme from the colour scheme, an optional cover accent and an
    /// optional blurred backdrop. `accent` is already filtered by the caller
    /// (`dynamic_accent` pref and a cover colour that passed `pick_accent`).
    pub fn build(dark: bool, accent: Option<Rgb>, blurred: Option<PathBuf>, blur_active: bool, tinted: bool) -> Self {
        let base = |d: &str, l: &str| hex(if dark { d } else { l });

        let default_solid = base(DARK_ACCENT, LIGHT_ACCENT);
        let default_standalone = base(DARK_ACCENT_STANDALONE, LIGHT_ACCENT_STANDALONE);
        let view_base = base("#0a0a0a", "#fcfcfc");

        let (solid, standalone) = match accent {
            Some(a) => {
                let solid = color::clamp_lightness(a, 0.45, 0.85);
                // Keep the filled accent readable against the Polaris surface.
                let solid = color::ensure_contrast(solid, base("#0a0a0a", "#fcfcfc"), 3.0);
                let view_bg = color::mix(view_base, solid, if dark { 0.10 } else { 0.12 });
                let standalone = color::ensure_contrast(solid, view_bg, color::WCAG_AAA);
                (solid, standalone)
            }
            None => (default_solid, default_standalone),
        };
        let accent_fg = WHITE;

        let window_base = base("#0a0a0a", "#fcfcfc");
        let view_base = base("#0a0a0a", "#fcfcfc");
        let header_base = base("#0a0a0a", "#fcfcfc");
        let sidebar_base = base("#000000", "#fafafa");
        let popover_base = base("#111111", "#ffffff");
        let card_base = base("#111111", "#ffffff");

        let tinted = tinted && accent.is_some();
        let mix_amount = if dark { 0.10 } else { 0.08 };
        let surface = |base: Rgb| if tinted { color::mix(base, solid, mix_amount) } else { base };

        let window_bg = surface(window_base);
        let view_bg = surface(view_base);
        let header_bg = surface(header_base);
        let sidebar_bg = surface(sidebar_base);
        let popover_bg = surface(popover_base);
        let card_bg = surface(card_base);

        let fg = if dark { hex("#f5f5f5") } else { hex("#27272a") };
        let dim = if dark { hex("#818181") } else { hex("#71717b") };
        let border = if dark { WHITE } else { hex("#e4e4e7") };

        let has_blur = blurred.is_some();
        let playing_row = color::mix(view_bg, solid, if dark { 0.18 } else { 0.12 });
        let playing_fg = if dark { standalone } else { color::ensure_contrast(standalone, playing_row, color::WCAG_AAA) };

        let (danger, warning, success) = if dark {
            (hex("#fb414a"), hex("#fe9a00"), hex("#00bc7d"))
        } else {
            (hex("#fb2c36"), hex("#fe9a00"), hex("#00bc7d"))
        };

        Self {
            dark,
            window_bg: hsla(window_bg, 1.0),
            view_bg: hsla(view_bg, 1.0),
            header_bg: hsla(header_bg, if blur_active { 0.0 } else { 1.0 }),
            sidebar_bg: hsla(sidebar_bg, if blur_active { 0.35 } else { 1.0 }),
            card_bg: hsla(card_bg, 1.0),
            card_hover: if dark { hsla(WHITE, 0.06) } else { hsla(hex("#f4f4f5"), 1.0) },
            popover_bg: hsla(popover_bg, 1.0),
            fg: hsla(fg, 1.0),
            dim_fg: hsla(dim, 1.0),
            border: hsla(border, if dark { 0.06 } else { 1.0 }),
            accent: hsla(solid, 1.0),
            accent_hover: if dark { hsla(hex("#007251"), 1.0) } else { hsla(hex("#008665"), 1.0) },
            accent_fg: hsla(accent_fg, 1.0),
            accent_text: hsla(standalone, 1.0),
            danger: hsla(danger, 1.0),
            danger_fg: hsla(WHITE, 1.0),
            warning: hsla(warning, 1.0),
            success: hsla(success, 1.0),
            hover: if dark { hsla(WHITE, 0.04) } else { hsla(hex("#f4f4f5"), 1.0) },
            selected: if dark { hsla(standalone, 0.18) } else { hsla(solid, 0.12) },
            playing_bg: if dark { hsla(solid, 0.24) } else { hsla(solid, 0.12) },
            playing_fg: hsla(playing_fg, 1.0),
            ring: hsla(standalone, 0.9),
            blurred,
            blur_active: blur_active && has_blur,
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
            t.colors.switch = colors.accent;
            t.colors.switch_thumb = colors.accent_fg;
            t.colors.slider_bar = colors.accent;
            t.colors.slider_thumb = colors.accent_fg;
            t.colors.scrollbar_thumb = colors.dim_fg;
            t.colors.scrollbar_thumb_hover = colors.fg;
            t.colors.selection = colors.selected;
            t.colors.overlay = gpui_kit::hsla(0.0, 0.0, 0.0, 0.45);
        });
    }
}

/// Convert a gpui `Rgba` helper for callers that already have one.
pub fn rgba_to_hsla(c: Rgba) -> Hsla {
    c.into()
}
