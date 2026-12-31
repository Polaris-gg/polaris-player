//! GPUI preferences dialog.
//!
//! A single dialog with a sidebar of five pages (General, Appearance, Lyrics,
//! Services, Advanced). Every control reads and writes prefs.json directly and
//! applies its change live where the backend exposes a setter.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Sizable as _, StyledExt as _, WindowExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    div, Div, px, AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window,
};
use serde_json::{json, Value};

use crate::core::CoreRef;
use crate::downloads::naming;
use crate::i18n::LANGUAGE_PREF;
use crate::net::ytmusic::{Account, AuthState, CHANNEL_PREF};
use crate::scrobbler::{Service, SERVICES};
use crate::state::PlayerEvent;
use crate::ui::account_dialogs::{self, pref_bool, pref_str, save_pref};
use crate::ui::components::icon;
use crate::ui::root::AppRoot;
use crate::ui::theme::{theme_for, AppTheme};

const HISTORY_MODES: [(&str, &str); 3] = [("immediate", "Immediately"), ("after_30s", "After 30 seconds"), ("never", "Never")];
const FORMAT_LABELS: [&str; 5] = ["Opus (smallest)", "MP3 (universal)", "M4A (Apple)", "FLAC (lossless)", "OGG (Vorbis)"];
const STRUCTURE_LABELS: [&str; 3] = ["Artist / Album / Song", "Artist / Song", "No folders"];
const DISPLAY_LABELS: [&str; 3] = ["App Name (Polaris Player)", "Artist", "Song Title"];
const MATCH_KEYS: [&str; 2] = ["quality", "strict"];
const MATCH_LABELS: [&str; 2] = ["Quality-aware", "Strict"];
const SECOND_LINE_LABELS: [&str; 5] = ["Off", "Auto", "Romanization", "Translation", "Background"];
const EFFECT_LABELS: [&str; 3] = ["Off", "Subtle", "Full"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum PrefPage {
    General,
    Appearance,
    Lyrics,
    Services,
    Advanced,
}

impl PrefPage {
    const ALL: [PrefPage; 5] = [PrefPage::General, PrefPage::Appearance, PrefPage::Lyrics, PrefPage::Services, PrefPage::Advanced];

    fn title(self) -> String {
        match self {
            PrefPage::General => tr!("General"),
            PrefPage::Appearance => tr!("Appearance"),
            PrefPage::Lyrics => tr!("Lyrics"),
            PrefPage::Services => tr!("Services"),
            PrefPage::Advanced => tr!("Advanced"),
        }
    }

    fn icon(self) -> IconName {
        match self {
            PrefPage::General => IconName::Settings,
            PrefPage::Appearance => IconName::Palette,
            PrefPage::Lyrics => IconName::Captions,
            PrefPage::Services => IconName::Server,
            PrefPage::Advanced => IconName::Wrench,
        }
    }
}

struct PreferencesView {
    core: CoreRef,
    root: Entity<AppRoot>,
    page: PrefPage,
    accounts: Vec<Account>,
    accounts_loading: bool,
    accounts_error: Option<String>,
    bars_slider: Entity<SliderState>,
    smoothing_slider: Entity<SliderState>,
    font_slider: Entity<SliderState>,
    active_slider: Entity<SliderState>,
    bars_value: f64,
    smoothing_value: f64,
    font_value: f64,
    active_value: f64,
    lastfm_connecting: bool,
    lastfm_status: Option<String>,
    _subs: Vec<Subscription>,
}

// -- element helpers ---------------------------------------------------------

fn heading(text: impl Into<SharedString>, theme: &AppTheme) -> Div {
    div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).text_color(theme.fg).child(text.into())
}

fn note(text: impl Into<SharedString>, theme: &AppTheme) -> Div {
    div().text_xs().line_height(px(17.0)).text_color(theme.dim_fg).child(text.into())
}

fn panel(theme: &AppTheme, children: Vec<AnyElement>) -> Div {
    div().w_full().flex().flex_col().rounded_lg().border_1().border_color(theme.border).bg(theme.card_bg).overflow_hidden().children(children)
}

fn block(title: impl Into<SharedString>, description: Option<String>, theme: &AppTheme, rows: Vec<AnyElement>) -> AnyElement {
    let mut column = div().w_full().flex().flex_col().gap_2().child(heading(title, theme));
    if let Some(description) = description {
        if !description.is_empty() {
            column = column.child(note(description, theme));
        }
    }
    column.child(panel(theme, rows)).into_any_element()
}

fn switch_row(
    id: &'static str,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    checked: bool,
    enabled: bool,
    theme: &AppTheme,
    on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let title: SharedString = title.into();
    let subtitle: SharedString = subtitle.into();
    let has_subtitle = !subtitle.is_empty();
    let title_color = if enabled { theme.fg } else { theme.dim_fg };
    div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_4()
        .px_3()
        .py_2p5()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(title_color).child(title))
                .when(has_subtitle, |el| el.child(div().text_xs().text_color(theme.dim_fg).child(subtitle))),
        )
        .child(Switch::new(id).checked(checked).disabled(!enabled).on_change(on_change))
        .into_any_element()
}

fn choice_row<H>(
    id: &'static str,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    options: Vec<(String, String)>,
    current: &str,
    enabled: bool,
    theme: &AppTheme,
    cx: &mut Context<PreferencesView>,
    apply: H,
) -> AnyElement
where
    H: Fn(&mut PreferencesView, &str, &mut Context<PreferencesView>) + 'static,
{
    let title: SharedString = title.into();
    let subtitle: SharedString = subtitle.into();
    let has_subtitle = !subtitle.is_empty();
    let title_color = if enabled { theme.fg } else { theme.dim_fg };
    let weak = cx.entity().downgrade();
    let apply: Rc<dyn Fn(&mut PreferencesView, &str, &mut Context<PreferencesView>)> = Rc::new(apply);
    let buttons = options
        .into_iter()
        .enumerate()
        .map(|(ix, (key, label))| {
            let selected = key == current;
            let weak = weak.clone();
            let apply = apply.clone();
            let click_key = key.clone();
            let button = if selected {
                Button::new((id, ix)).small().label(SharedString::from(label)).primary()
            } else {
                Button::new((id, ix)).small().label(SharedString::from(label)).outline()
            };
            button.disabled(!enabled).on_click(move |_, _, cx| {
                let key = click_key.clone();
                let _ = weak.update(cx, |this, cx| apply(this, &key, cx));
            })
        })
        .collect::<Vec<_>>();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_2()
        .px_3()
        .py_2p5()
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(title_color).child(title))
                .when(has_subtitle, |el| el.child(div().text_xs().text_color(theme.dim_fg).child(subtitle))),
        )
        .child(div().w_full().flex().flex_row().flex_wrap().gap_1().children(buttons))
        .into_any_element()
}

fn slider_row(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    value_text: String,
    slider: &Entity<SliderState>,
    enabled: bool,
    theme: &AppTheme,
) -> AnyElement {
    let title: SharedString = title.into();
    let subtitle: SharedString = subtitle.into();
    let has_subtitle = !subtitle.is_empty();
    let title_color = if enabled { theme.fg } else { theme.dim_fg };
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_2()
        .px_3()
        .py_2p5()
        .child(
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(title_color).child(title))
                        .when(has_subtitle, |el| el.child(div().text_xs().text_color(theme.dim_fg).child(subtitle))),
                )
                .child(div().flex_none().text_xs().text_color(theme.dim_fg).child(value_text)),
        )
        .child(Slider::new(slider).horizontal().disabled(!enabled).w_full())
        .into_any_element()
}

fn avatar(name: &str, size: f32, theme: &AppTheme) -> Div {
    let initial = name
        .chars()
        .find(|c| !c.is_whitespace())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_owned());
    div()
        .flex_none()
        .size(px(size))
        .rounded_full()
        .bg(theme.selected)
        .flex()
        .items_center()
        .justify_center()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.accent_text)
        .child(initial)
}

fn provider_blurb(name: &str) -> String {
    match name {
        "Apple Music" => tr!("Word-level timing. Best coverage for Western pop"),
        "BetterLyrics" => tr!("Word-level timing. Mirrors Apple's database"),
        "Unison" => format!("Lyrics from Unison (https://unison.boidu.dev). {}", tr!("Community word-level timing")),
        "BiniLyrics" => tr!("Word-level timing. Strong on Japanese tracks"),
        "NetEase" => tr!("Line-synced. Romanization and translation for CJK"),
        "QQ Music" => tr!("Word-level timing. Strong on Japanese and Chinese tracks"),
        "LRCLIB" => tr!("Line-synced. Large community LRC database"),
        "YouTube Captions" => tr!("Line-synced. Subtitles written for music videos"),
        "YouTube Music" => tr!("Plain text, no timing. Always available when signed in"),
        _ => String::new(),
    }
}

impl PreferencesView {
    fn new(core: CoreRef, root: Entity<AppRoot>, cx: &mut Context<Self>) -> Self {
        let prefs = core.paths.read_prefs();
        let bars_value = prefs.get("visualizer_bars").and_then(Value::as_f64).unwrap_or(56.0).clamp(16.0, 100.0);
        let smoothing_value = prefs.get("visualizer_smoothing").and_then(Value::as_f64).unwrap_or(1.5).clamp(1.1, 3.0);
        let font_value = core.lyrics.prefs().font_scale().clamp(0.5, 1.45);
        let active_value = core.lyrics.prefs().active_scale().clamp(1.0, 1.3);

        let bars_slider = cx.new(|_| SliderState::new().min(16.0).max(100.0).step(4.0).default_value(bars_value as f32));
        let smoothing_slider = cx.new(|_| SliderState::new().min(1.1).max(3.0).step(0.05).default_value(smoothing_value as f32));
        let font_slider = cx.new(|_| SliderState::new().min(0.5).max(1.45).step(0.05).default_value(font_value as f32));
        let active_slider = cx.new(|_| SliderState::new().min(1.0).max(1.3).step(0.01).default_value(active_value as f32));

        let mut subs = Vec::new();
        subs.push(cx.subscribe(&bars_slider, |this: &mut Self, state: Entity<SliderState>, event: &SliderEvent, cx: &mut Context<Self>| {
            if matches!(event, SliderEvent::Change(_) | SliderEvent::Release(_)) {
                let value = f64::from(state.read(cx).value().start()).round().clamp(16.0, 100.0);
                if (value - this.bars_value).abs() > f64::EPSILON {
                    this.bars_value = value;
                    this.save("visualizer_bars", json!(value as u64), cx);
                }
            }
        }));
        subs.push(cx.subscribe(&smoothing_slider, |this: &mut Self, state: Entity<SliderState>, event: &SliderEvent, cx: &mut Context<Self>| {
            if matches!(event, SliderEvent::Change(_) | SliderEvent::Release(_)) {
                let value = ((f64::from(state.read(cx).value().start()) * 100.0).round() / 100.0).clamp(1.1, 3.0);
                if (value - this.smoothing_value).abs() > 1e-4 {
                    this.smoothing_value = value;
                    this.save("visualizer_smoothing", json!(value), cx);
                }
            }
        }));
        subs.push(cx.subscribe(&font_slider, |this: &mut Self, state: Entity<SliderState>, event: &SliderEvent, cx: &mut Context<Self>| {
            if matches!(event, SliderEvent::Change(_) | SliderEvent::Release(_)) {
                let value = ((f64::from(state.read(cx).value().start()) * 100.0).round() / 100.0).clamp(0.5, 1.45);
                if (value - this.font_value).abs() > 1e-4 {
                    this.font_value = value;
                    this.core.lyrics.prefs().set_font_scale(value);
                    this.touch(cx);
                }
            }
        }));
        subs.push(cx.subscribe(&active_slider, |this: &mut Self, state: Entity<SliderState>, event: &SliderEvent, cx: &mut Context<Self>| {
            if matches!(event, SliderEvent::Change(_) | SliderEvent::Release(_)) {
                let value = ((f64::from(state.read(cx).value().start()) * 100.0).round() / 100.0).clamp(1.0, 1.3);
                if (value - this.active_value).abs() > 1e-4 {
                    this.active_value = value;
                    this.core.lyrics.prefs().set_active_scale(value);
                    this.touch(cx);
                }
            }
        }));
        subs.push(cx.subscribe(&core.hub, |this: &mut Self, _hub: Entity<crate::core::PlayerHub>, event: &PlayerEvent, cx: &mut Context<Self>| {
            if matches!(event, PlayerEvent::Auth) {
                this.accounts_error = None;
                this.load_accounts(cx);
                cx.notify();
            }
        }));

        // Keep the Discord status and queued-listen count honest while the dialog is open.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_this, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();

        let mut this = Self {
            core,
            root,
            page: PrefPage::General,
            accounts: Vec::new(),
            accounts_loading: false,
            accounts_error: None,
            bars_slider,
            smoothing_slider,
            font_slider,
            active_slider,
            bars_value,
            smoothing_value,
            font_value,
            active_value,
            lastfm_connecting: false,
            lastfm_status: None,
            _subs: subs,
        };
        this.load_accounts(cx);
        this
    }

    fn save(&mut self, key: &str, value: Value, cx: &mut Context<Self>) {
        save_pref(&self.core, key, value);
        self.touch(cx);
    }

    fn touch(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let _ = root.update(cx, |root, cx| root.on_prefs_changed(cx));
        cx.notify();
    }

    fn toast(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.root.update(cx, |root, cx| root.toast(message, cx));
    }

    fn load_accounts(&mut self, cx: &mut Context<Self>) {
        if !self.core.net.client().is_authenticated() {
            self.accounts.clear();
            self.accounts_loading = false;
            self.accounts_error = None;
            return;
        }
        if self.accounts_loading {
            return;
        }
        self.accounts_loading = true;
        self.accounts_error = None;
        let client = self.core.net.client().clone();
        let handle = self.core.net.spawn(async move { client.accounts().await });
        cx.spawn(async move |this, cx| {
            let outcome = handle.await;
            let _ = this.update(cx, |this, cx| {
                this.accounts_loading = false;
                match outcome {
                    Ok(Ok(accounts)) => {
                        this.accounts = accounts;
                        this.accounts_error = None;
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(%err, "account list failed");
                        this.accounts_error = Some(err.to_string());
                    }
                    Err(err) => {
                        tracing::warn!(%err, "account list task failed");
                        this.accounts_error = Some("Could not load the channels".to_owned());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn switch_channel(&mut self, page_id: Option<String>, name: String, cx: &mut Context<Self>) {
        if self.core.net.client().channel() == page_id {
            return;
        }
        save_pref(&self.core, CHANNEL_PREF, Value::String(page_id.clone().unwrap_or_default()));
        let client = self.core.net.client().clone();
        let handle = self.core.net.spawn(async move { client.set_channel(page_id).await });
        let root = self.root.clone();
        let core = self.core.clone();
        cx.spawn(async move |this, cx| {
            let outcome = handle.await;
            let _ = this.update(cx, |this, cx| {
                match outcome {
                    Ok(Ok(state)) if state.is_authenticated() => {
                        core.net.caches().clear_library_ids();
                        let chosen = name.clone();
                        let _ = root.update(cx, |root, cx| {
                            root.toast(tr!("Now using {name}", name = chosen), cx);
                            root.refresh_library(cx);
                        });
                        this.load_accounts(cx);
                    }
                    other => {
                        tracing::warn!(?other, "channel switch failed");
                        let _ = root.update(cx, |root, cx| root.toast(tr!("Could not switch the channel"), cx));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // -- account / channel ---------------------------------------------------

    fn account_rows(&mut self, theme: &AppTheme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let auth = self.core.net.client().auth_state();
        let row = match &auth {
            AuthState::Authenticated(info) => {
                let name = if info.name.is_empty() { tr!("Signed in") } else { info.name.clone() };
                let handle = info
                    .handle
                    .clone()
                    .filter(|h| !h.is_empty())
                    .unwrap_or_else(|| tr!("YouTube Music account"));
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .px_3()
                    .py_3()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .min_w_0()
                            .flex_1()
                            .child(avatar(&name, 36.0, theme))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(theme.fg).truncate().child(name))
                                    .child(note(handle, theme)),
                            ),
                    )
                    .child(
                        Button::new("prefs-sign-out")
                            .danger()
                            .rounded_full()
                            .label(tr!("Sign Out"))
                            .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| {
                                let _ = this.root.update(cx, |root, cx| root.sign_out(cx));
                                window.close_dialog(cx);
                            })),
                    )
                    .into_any_element()
            }
            _ => div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_4()
                .px_3()
                .py_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(theme.fg).child(tr!("Not signed in")))
                        .child(note(
                            tr!("Sign in to YouTube Music to access your library. Playlists and likes stay on this device until then."),
                            theme,
                        )),
                )
                .child(
                    Button::new("prefs-sign-in")
                        .primary()
                        .rounded_full()
                        .label(tr!("Sign In"))
                        .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| {
                            account_dialogs::open_login(this.core.clone(), this.root.clone(), window, cx);
                        })),
                )
                .into_any_element(),
        };
        vec![row]
    }

    fn channel_rows(&mut self, theme: &AppTheme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if !matches!(self.core.net.client().auth_state(), AuthState::Authenticated(_)) {
            return Vec::new();
        }
        if self.accounts_loading {
            return vec![div().w_full().px_3().py_3().child(note(tr!("Loading channels..."), theme)).into_any_element()];
        }
        if self.accounts_error.is_some() {
            return vec![div().w_full().px_3().py_3().child(note(tr!("Could not load the channels"), theme)).into_any_element()];
        }
        if self.accounts.len() <= 1 {
            return vec![div().w_full().px_3().py_3().child(note(tr!("This account has no other channels"), theme)).into_any_element()];
        }
        let current = self.core.net.client().channel();
        let accounts = self.accounts.clone();
        accounts
            .into_iter()
            .enumerate()
            .map(|(ix, account)| {
                let selected = account.page_id == current || (current.is_none() && account.selected);
                let subtitle = account.handle.clone().or(account.byline.clone()).unwrap_or_default();
                let has_subtitle = !subtitle.is_empty();
                let display_name = account.name.clone();
                let page_id = account.page_id.clone();
                let click_name = account.name.clone();
                let base = div()
                    .id(("prefs-channel-row", ix))
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.hover))
                    .child(avatar(&display_name, 30.0, theme))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(theme.fg).truncate().child(display_name))
                            .when(has_subtitle, |el| el.child(div().text_xs().text_color(theme.dim_fg).truncate().child(subtitle))),
                    )
                    .on_click(cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                        this.switch_channel(page_id.clone(), click_name.clone(), cx);
                    }));
                if selected {
                    base.bg(theme.selected).child(icon(IconName::Check, 18.0, theme.accent_text)).into_any_element()
                } else {
                    base.into_any_element()
                }
            })
            .collect()
    }

    // -- general page --------------------------------------------------------

    fn general_page(&mut self, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        let mut out: Vec<AnyElement> = Vec::new();

        let account_rows = self.account_rows(theme, cx);
        out.push(block(tr!("Account"), None, theme, account_rows));
        let channel_rows = self.channel_rows(theme, cx);
        if !channel_rows.is_empty() {
            out.push(block(tr!("Channel"), None, theme, channel_rows));
        }

        let mut playback: Vec<AnyElement> = Vec::new();
        playback.push(switch_row(
            "pref-background-play",
            tr!("Background Playback"),
            tr!("Allow music to keep playing when the window is closed"),
            pref_bool(&self.core, "background_play", true),
            true,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                this.save("background_play", json!(*checked), cx);
            }),
        ));
        let restore = pref_bool(&self.core, "restore_queue", true);
        playback.push(switch_row(
            "pref-restore-queue",
            tr!("Restore Queue on Startup"),
            tr!("Come back to the queue, song and position you left"),
            restore,
            true,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                this.save("restore_queue", json!(*checked), cx);
                this.core.player.set_keep_session(*checked);
            }),
        ));
        playback.push(switch_row(
            "pref-autoplay-on-start",
            tr!("Play on Startup"),
            tr!("Start the restored song as soon as the app opens"),
            pref_bool(&self.core, "autoplay_on_start", false),
            true,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                this.save("autoplay_on_start", json!(*checked), cx);
            }),
        ));
        playback.push(switch_row(
            "pref-auto-open-queue",
            tr!("Open Queue When Playback Starts"),
            tr!("Show the queue sidebar when you start a song, an album or a playlist"),
            pref_bool(&self.core, "auto_open_queue", false),
            true,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                this.save("auto_open_queue", json!(*checked), cx);
            }),
        ));
        playback.push(switch_row(
            "pref-prefer-song-versions",
            tr!("Prefer Song Versions"),
            tr!("Play, queue and download the song in place of its music video when one is found by title and artist"),
            pref_bool(&self.core, "prefer_song_versions", true),
            true,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                this.save("prefer_song_versions", json!(*checked), cx);
                crate::net::twins::set_enabled(*checked);
            }),
        ));
        playback.push(switch_row(
            "pref-radio-from-songs",
            tr!("Start a Radio from Songs"),
            tr!("A song played from search or Home continues with similar songs, not the rest of the list"),
            pref_bool(&self.core, "radio_from_songs", false),
            true,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                this.save("radio_from_songs", json!(*checked), cx);
            }),
        ));
        #[cfg(target_os = "linux")]
        playback.push(switch_row(
            "pref-duck-other-players",
            tr!("Lower Volume for Other Players"),
            tr!("Turn the music down while another app plays media, like a voice message in a browser"),
            pref_bool(&self.core, "duck_for_other_players", false),
            true,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                this.save("duck_for_other_players", json!(*checked), cx);
            }),
        ));
        playback.push(switch_row(
            "pref-normalize-volume",
            tr!("Normalize Volume"),
            tr!("Turn loud songs down to match the rest, using YouTube's loudness measurements"),
            pref_bool(&self.core, "normalize_volume", true),
            true,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                this.save("normalize_volume", json!(*checked), cx);
                this.core.player.set_normalize_volume(*checked);
            }),
        ));
        let history_options = HISTORY_MODES.iter().map(|(key, label)| ((*key).to_owned(), crate::i18n::gettext(label))).collect::<Vec<_>>();
        let history_current = pref_str(&self.core, "history_mode", "immediate");
        playback.push(choice_row(
            "pref-history-mode",
            tr!("Record Plays to History"),
            tr!("When a song counts as played, for YouTube Music or, signed out, for Home on this device"),
            history_options,
            &history_current,
            true,
            theme,
            cx,
            |this, key, cx| {
                this.save("history_mode", json!(key), cx);
                this.core.player.set_history_mode(key);
            },
        ));
        playback.push(switch_row(
            "pref-force-offline",
            tr!("Force Offline Mode"),
            tr!("Disable all network requests and use only downloaded content"),
            pref_bool(&self.core, "force_offline", false),
            true,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                let on = *checked;
                this.save("force_offline", json!(on), cx);
                crate::net::offline::set_sealed(on);
                this.core.online.invalidate();
                this.core.player.offline_changed();
            }),
        ));
        out.push(block(tr!("Playback"), None, theme, playback));

        let folder = self.core.paths.music_dir().display().to_string();
        let mut downloads: Vec<AnyElement> = Vec::new();
        let format_options = naming::FORMATS
            .iter()
            .zip(FORMAT_LABELS.iter())
            .map(|((key, _), label)| ((*key).to_owned(), crate::i18n::gettext(label)))
            .collect::<Vec<_>>();
        let format_current = naming::preferred_format(&self.core.paths);
        downloads.push(choice_row(
            "pref-download-format",
            tr!("Audio Format"),
            tr!("Songs are saved to {folder}", folder = folder),
            format_options,
            &format_current,
            true,
            theme,
            cx,
            |this, key, cx| {
                this.save("download_format", json!(key), cx);
            },
        ));
        let structure_options = naming::FOLDER_STRUCTURES
            .iter()
            .zip(STRUCTURE_LABELS.iter())
            .map(|(key, label)| ((*key).to_owned(), crate::i18n::gettext(label)))
            .collect::<Vec<_>>();
        let structure_current = naming::folder_structure(&self.core.paths);
        downloads.push(choice_row(
            "pref-folder-structure",
            tr!("Folder Structure"),
            tr!("How new downloads are organized on disk"),
            structure_options,
            &structure_current,
            true,
            theme,
            cx,
            |this, key, cx| {
                if pref_str(&this.core, "download_folder_structure", naming::DEFAULT_FOLDER_STRUCTURE) == key {
                    return;
                }
                this.save("download_folder_structure", json!(key), cx);
                this.reorganize(cx, &tr!("Structure saved. Existing files will be reorganized after downloads finish."));
            },
        ));
        downloads.push(
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_4()
                .px_3()
                .py_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(theme.fg).child(tr!("Download Folder")))
                        .child(note(folder.clone(), theme)),
                )
                .child(
                    Button::new("pref-download-folder")
                        .secondary()
                        .rounded_full()
                        .label(tr!("Change..."))
                        .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| {
                            this.pick_download_folder(window, cx);
                        })),
                )
                .into_any_element(),
        );
        downloads.push(switch_row(
            "pref-use-songs-subdir",
            tr!("Use Songs Subfolder"),
            tr!("Place downloads inside a Songs/ subfolder within the music directory"),
            naming::use_songs_subdir(&self.core.paths),
            true,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                this.save("use_songs_subdir", json!(*checked), cx);
                this.reorganize(cx, &tr!("Subfolder setting saved. Existing files will be reorganized after downloads finish."));
            }),
        ));
        downloads.push(switch_row(
            "pref-download-liked",
            tr!("Download Liked Songs"),
            tr!("Download a song when you like it"),
            pref_bool(&self.core, "download_liked", false),
            true,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                this.save("download_liked", json!(*checked), cx);
                this.core.player.set_download_liked(*checked);
            }),
        ));
        out.push(block(tr!("Downloads"), None, theme, downloads));

        let updates = vec![
            switch_row(
                "pref-show-release-notes",
                tr!("Release Notes After Updates"),
                tr!("Open what's new once for each new version"),
                pref_bool(&self.core, account_dialogs::SHOW_RELEASE_NOTES_PREF, true),
                true,
                theme,
                cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                    this.save(account_dialogs::SHOW_RELEASE_NOTES_PREF, json!(*checked), cx);
                }),
            ),
            switch_row(
                "pref-show-donation-prompt",
                tr!("Donation Prompts"),
                tr!("Show the Ko-fi and GitHub Sponsors banner under the release notes"),
                pref_bool(&self.core, account_dialogs::SHOW_DONATION_PROMPT_PREF, true),
                true,
                theme,
                cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                    this.save(account_dialogs::SHOW_DONATION_PROMPT_PREF, json!(*checked), cx);
                }),
            ),
        ];
        out.push(block(tr!("Updates"), None, theme, updates));

        let languages = crate::i18n::languages();
        if !languages.is_empty() {
            let mut options = vec![(String::new(), tr!("System Default"))];
            for (code, name) in languages {
                options.push((code.to_owned(), name));
            }
            let current = pref_str(&self.core, LANGUAGE_PREF, "");
            let row = choice_row(
                "pref-language",
                tr!("Language"),
                tr!("Applies on next launch."),
                options,
                &current,
                true,
                theme,
                cx,
                |this, key, cx| {
                    this.save(LANGUAGE_PREF, json!(key), cx);
                    this.toast(tr!("The language changes after a restart."), cx);
                },
            );
            out.push(block(tr!("Language"), None, theme, vec![row]));
        }

        div().w_full().flex().flex_col().gap_5().children(out).into_any_element()
    }

    // -- appearance page -----------------------------------------------------

    fn appearance_page(&mut self, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        let mut out: Vec<AnyElement> = Vec::new();

        let theme_rows = vec![
            switch_row(
                "pref-blurred-background",
                tr!("Blurred Cover Background"),
                tr!("Use the current track's cover as a blurred window background"),
                pref_bool(&self.core, "blurred_background", false),
                true,
                theme,
                cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                    this.save("blurred_background", json!(*checked), cx);
                }),
            ),
            switch_row(
                "pref-dynamic-accent",
                tr!("Dynamic Cover Color"),
                tr!("Match the app accent color to the current track's cover"),
                pref_bool(&self.core, "dynamic_accent", false),
                true,
                theme,
                cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                    this.save("dynamic_accent", json!(*checked), cx);
                }),
            ),
            switch_row(
                "pref-tinted-background",
                tr!("Tinted Background"),
                tr!("Tint the app background with accent color when Dynamic Cover Color is on"),
                pref_bool(&self.core, "tinted_background", false),
                true,
                theme,
                cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                    this.save("tinted_background", json!(*checked), cx);
                }),
            ),
        ];
        out.push(block(tr!("Theme"), None, theme, theme_rows));

        let sidebar_checked = pref_str(&self.core, "sidebar_position", "left") == "right";
        let layout_rows = vec![switch_row(
            "pref-sidebar-right",
            tr!("Queue on the Right"),
            tr!("Place the queue sidebar on the right edge of the window"),
            sidebar_checked,
            true,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                let value = if *checked { "right" } else { "left" };
                this.save("sidebar_position", json!(value), cx);
            }),
        )];
        out.push(block(tr!("Layout"), None, theme, layout_rows));

        let visualizer_enabled = pref_bool(&self.core, "visualizer_enabled", true);
        let bars_text = format!("{}", self.bars_value.round() as i64);
        let smoothing_text = format!("{:.2}", self.smoothing_value);
        let visualizer_rows = vec![
            switch_row(
                "pref-visualizer-enabled",
                tr!("Enable Visualizer"),
                tr!("Show audio bars beneath the cover art"),
                visualizer_enabled,
                true,
                theme,
                cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                    this.save("visualizer_enabled", json!(*checked), cx);
                }),
            ),
            slider_row(
                tr!("Bar Count"),
                tr!("Number of bars in the visualizer (more = finer)"),
                bars_text,
                &self.bars_slider,
                visualizer_enabled,
                theme,
            ),
            slider_row(
                tr!("Smoothing"),
                tr!("Higher = tighter spikes, lower = peaks bleed into neighbors"),
                smoothing_text,
                &self.smoothing_slider,
                visualizer_enabled,
                theme,
            ),
        ];
        out.push(block(
            tr!("Visualizer"),
            Some(tr!("Bar visualizer beneath the cover art in the expanded player")),
            theme,
            visualizer_rows,
        ));

        div().w_full().flex().flex_col().gap_5().children(out).into_any_element()
    }

    // -- lyrics page ---------------------------------------------------------

    fn lyrics_page(&mut self, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        let mut out: Vec<AnyElement> = Vec::new();
        let order = self.core.lyrics.prefs().full_provider_order();
        let disabled = self.core.lyrics.prefs().disabled_providers();
        let count = order.len();
        let provider_rows = order
            .into_iter()
            .enumerate()
            .map(|(ix, name)| {
                let enabled = !disabled.contains(&name);
                let up_name = name.clone();
                let down_name = name.clone();
                let switch_name = name.clone();
                let row = div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if enabled { theme.fg } else { theme.dim_fg })
                                    .child(format!("{}. {name}", ix + 1)),
                            )
                            .child(note(provider_blurb(&name), theme)),
                    )
                    .child(
                        Button::new(("lyrics-up", ix))
                            .ghost()
                            .icon(icon(IconName::ArrowUp, 14.0, if ix > 0 { theme.fg } else { theme.dim_fg }))
                            .disabled(ix == 0)
                            .on_click(cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                                this.move_provider(&up_name, -1, cx);
                            })),
                    )
                    .child(
                        Button::new(("lyrics-down", ix))
                            .ghost()
                            .icon(icon(IconName::ArrowDown, 14.0, if ix + 1 < count { theme.fg } else { theme.dim_fg }))
                            .disabled(ix + 1 >= count)
                            .on_click(cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                                this.move_provider(&down_name, 1, cx);
                            })),
                    )
                    .child(
                        Switch::new(("lyrics-enabled", ix))
                            .checked(enabled)
                            .on_change(cx.listener(move |this: &mut Self, checked: &bool, _, cx| {
                                this.toggle_provider(&switch_name, *checked, cx);
                            })),
                    );
                row.into_any_element()
            })
            .collect::<Vec<_>>();
        out.push(block(
            tr!("Search Queue"),
            Some(tr!("Tried from the top down. Switch one off to skip it.")),
            theme,
            provider_rows,
        ));

        let mut matching: Vec<AnyElement> = Vec::new();
        let match_options = MATCH_KEYS.iter().zip(MATCH_LABELS.iter()).map(|(key, label)| ((*key).to_owned(), crate::i18n::gettext(label))).collect::<Vec<_>>();
        let match_current = self.core.lyrics.prefs().match_mode();
        matching.push(choice_row(
            "pref-lyrics-match",
            tr!("When to Stop Searching"),
            tr!("Quality-aware keeps looking for synced lyrics before settling for plain text. Strict takes the first hit of any kind."),
            match_options,
            &match_current,
            true,
            theme,
            cx,
            |this, key, cx| {
                this.core.lyrics.prefs().set_match_mode(key);
                this.touch(cx);
            },
        ));
        out.push(block(tr!("Matching"), None, theme, matching));

        let mut second_line: Vec<AnyElement> = Vec::new();
        let second_options = crate::lyrics::prefs::SECOND_LINE_MODES
            .iter()
            .zip(SECOND_LINE_LABELS.iter())
            .map(|(key, label)| ((*key).to_owned(), crate::i18n::gettext(label)))
            .collect::<Vec<_>>();
        let second_current = self.core.lyrics.prefs().second_line_mode();
        second_line.push(choice_row(
            "pref-lyrics-second-line",
            tr!("Show"),
            tr!("An extra line under each lyric. Auto picks a romanization for non-Latin scripts and background vocals otherwise. What's available depends on the provider."),
            second_options,
            &second_current,
            true,
            theme,
            cx,
            |this, key, cx| {
                this.core.lyrics.prefs().set_second_line_mode(key);
                this.touch(cx);
            },
        ));
        out.push(block(tr!("Second Line"), None, theme, second_line));

        let mut effects: Vec<AnyElement> = Vec::new();
        let effect_options = crate::lyrics::prefs::EFFECTS_LEVELS
            .iter()
            .zip(EFFECT_LABELS.iter())
            .map(|(key, label)| ((*key).to_owned(), crate::i18n::gettext(label)))
            .collect::<Vec<_>>();
        let effect_current = self.core.lyrics.prefs().effects_level();
        effects.push(choice_row(
            "pref-lyrics-effects",
            tr!("Level"),
            tr!("Subtle fades each word in over the time it's actually held and grows the active line. Full adds a glow on the active line and blurs the lines furthest from it."),
            effect_options,
            &effect_current,
            true,
            theme,
            cx,
            |this, key, cx| {
                this.core.lyrics.prefs().set_effects_level(key);
                this.touch(cx);
            },
        ));
        effects.push(switch_row(
            "pref-lyrics-line-sweep",
            tr!("Emulate Word Timing"),
            tr!("On sources with no word timing, move the highlight across the line instead of lighting the whole line at once"),
            self.core.lyrics.prefs().line_sweep(),
            true,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                this.core.lyrics.prefs().set_line_sweep(*checked);
                this.touch(cx);
            }),
        ));
        out.push(block(tr!("Effects"), None, theme, effects));

        let effects_on = self.core.lyrics.prefs().effects_level() != "off";
        let font_text = format!("{:.2}", self.font_value);
        let active_text = format!("{:.2}", self.active_value);
        let size_rows = vec![
            slider_row(tr!("Lyrics Size"), "", font_text, &self.font_slider, true, theme),
            slider_row(
                tr!("Active Line Size"),
                tr!("Disabled when lyric effects are off"),
                active_text,
                &self.active_slider,
                effects_on,
                theme,
            ),
        ];
        out.push(block(
            tr!("Text Size"),
            Some(tr!("Resting size of the lyric column, and how much bigger the line being sung is drawn.")),
            theme,
            size_rows,
        ));

        let clear_row = div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_4()
            .px_3()
            .py_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(theme.fg).child(tr!("Clear Cached Lyrics")))
                    .child(note(tr!("Queue changes only apply to tracks that aren't cached yet"), theme)),
            )
            .child(
                Button::new("pref-clear-lyrics")
                    .danger()
                    .rounded_full()
                    .label(tr!("Clear Cached Lyrics"))
                    .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, _, cx| {
                        let removed = this.core.lyrics.cache().clear_all();
                        let message = if removed > 0 {
                            trn!("Cleared {n} cached track(s)", "Cleared {n} cached track(s)", removed)
                        } else {
                            tr!("No cached lyrics to clear")
                        };
                        this.toast(message, cx);
                        this.touch(cx);
                    })),
            )
            .into_any_element();
        out.push(block(tr!("Cache"), None, theme, vec![clear_row]));

        div().w_full().flex().flex_col().gap_5().children(out).into_any_element()
    }

    fn move_provider(&mut self, name: &str, delta: i32, cx: &mut Context<Self>) {
        let mut order = self.core.lyrics.prefs().full_provider_order();
        let Some(i) = order.iter().position(|n| n == name) else {
            return;
        };
        let j = i as i32 + delta;
        if j < 0 || j as usize >= order.len() {
            return;
        }
        order.swap(i, j as usize);
        self.core.lyrics.prefs().set_provider_order(&order);
        self.touch(cx);
    }

    fn toggle_provider(&mut self, name: &str, enabled: bool, cx: &mut Context<Self>) {
        if !enabled && self.core.lyrics.prefs().provider_order().len() <= 1 {
            self.toast(tr!("Keep at least one lyrics provider enabled"), cx);
            return;
        }
        self.core.lyrics.prefs().set_provider_enabled(name, enabled);
        self.touch(cx);
    }

    // -- services page -------------------------------------------------------

    fn services_page(&mut self, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        let mut out: Vec<AnyElement> = Vec::new();

        let discord_enabled = pref_bool(&self.core, "discord_rpc_enabled", true);
        let mut discord_rows: Vec<AnyElement> = Vec::new();
        discord_rows.push(
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_4()
                .px_3()
                .py_2p5()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(theme.fg).child(tr!("Connection Status")))
                .child(div().flex_none().text_xs().text_color(theme.dim_fg).child(self.core.discord.status()))
                .into_any_element(),
        );
        discord_rows.push(switch_row(
            "pref-discord-enabled",
            tr!("Enable Discord RPC"),
            tr!("Show what you're listening to on Discord"),
            discord_enabled,
            true,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                let on = *checked;
                this.save("discord_rpc_enabled", json!(on), cx);
                this.core.discord.set_enabled(on);
            }),
        ));
        let display_options = crate::discord::STATUS_DISPLAY_KEYS
            .iter()
            .zip(DISPLAY_LABELS.iter())
            .map(|(key, label)| ((*key).to_owned(), crate::i18n::gettext(label)))
            .collect::<Vec<_>>();
        let display_current = pref_str(&self.core, "discord_rpc_status_display", crate::discord::STATUS_DISPLAY_DEFAULT);
        discord_rows.push(choice_row(
            "pref-discord-display",
            tr!("Status Display"),
            tr!("What appears in the status line under your name"),
            display_options,
            &display_current,
            discord_enabled,
            theme,
            cx,
            |this, key, cx| {
                this.save("discord_rpc_status_display", json!(key), cx);
            },
        ));
        discord_rows.push(switch_row(
            "pref-discord-hide-pause",
            tr!("Hide on Pause"),
            tr!("Hide Discord RPC when music is paused"),
            pref_bool(&self.core, "discord_rpc_hide_pause_enabled", false),
            discord_enabled,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                this.save("discord_rpc_hide_pause_enabled", json!(*checked), cx);
            }),
        ));
        discord_rows.push(switch_row(
            "pref-discord-small-icon",
            tr!("Show Play/Pause Icon"),
            tr!("Display a small play or pause indicator on the album art"),
            pref_bool(&self.core, "discord_rpc_small_icon_enabled", true),
            discord_enabled,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                this.save("discord_rpc_small_icon_enabled", json!(*checked), cx);
            }),
        ));
        out.push(block(tr!("Discord Rich Presence"), None, theme, discord_rows));

        let mut scrobble_rows: Vec<AnyElement> = Vec::new();
        scrobble_rows.push(switch_row(
            "pref-scrobble-enabled",
            tr!("Enable Scrobbling"),
            tr!("Submit a play once you've heard half a track, or four minutes"),
            pref_bool(&self.core, "scrobble_enabled", true),
            true,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                let on = *checked;
                this.save("scrobble_enabled", json!(on), cx);
                this.core.scrobbler.set_enabled(on);
            }),
        ));
        scrobble_rows.push(switch_row(
            "pref-scrobble-now-playing",
            tr!("Send \"Now Playing\""),
            tr!("Show the current track on your profile while it plays"),
            pref_bool(&self.core, "scrobble_now_playing", true),
            true,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                let on = *checked;
                this.save("scrobble_now_playing", json!(on), cx);
                this.core.scrobbler.set_now_playing_enabled(on);
            }),
        ));

        let lastfm_connecting = self.lastfm_connecting;
        for (ix, service) in SERVICES.into_iter().enumerate() {
            let configured = service != Service::LastFm || self.core.scrobbler.lastfm_configured();
            let connected = self.core.scrobbler.is_connected(service);
            let subtitle = if !configured {
                tr!("This build ships without Last.fm API credentials")
            } else if connected {
                let name = self.core.scrobbler.username(service);
                if name.is_empty() {
                    tr!("Connected")
                } else {
                    tr!("Connected as {name}", name = name)
                }
            } else if service == Service::LastFm && lastfm_connecting {
                self.lastfm_status.clone().unwrap_or_else(|| tr!("Waiting for approval in your browser..."))
            } else {
                let error = self.core.scrobbler.last_error();
                if error.starts_with(service.label()) {
                    error
                } else {
                    tr!("Not connected")
                }
            };
            let button = if connected {
                Button::new(("pref-service", ix))
                    .secondary()
                    .rounded_full()
                    .label(tr!("Disconnect"))
                    .on_click(cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                        this.core.scrobbler.disconnect(service);
                        this.toast(tr!("Disconnected from {service}", service = service.label()), cx);
                        cx.notify();
                    }))
            } else {
                let enabled = configured && !(service == Service::LastFm && lastfm_connecting);
                Button::new(("pref-service", ix))
                    .primary()
                    .rounded_full()
                    .label(tr!("Connect"))
                    .disabled(!enabled)
                    .on_click(cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| {
                        this.begin_connect(service, window, cx);
                    }))
            };
            scrobble_rows.push(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .px_3()
                    .py_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(theme.fg).child(service.label()))
                            .child(note(subtitle, theme)),
                    )
                    .child(button)
                    .into_any_element(),
            );
        }
        let pending = self.core.scrobbler.pending_count();
        if pending > 0 {
            scrobble_rows.push(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .px_3()
                    .py_2p5()
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(theme.fg).child(tr!("Queued Listens")))
                    .child(
                        div()
                            .flex_1()
                            .text_right()
                            .child(note(
                                trn!(
                                    "{n} play saved while offline, retried automatically",
                                    "{n} plays saved while offline, retried automatically",
                                    pending
                                ),
                                theme,
                            )),
                    )
                    .into_any_element(),
            );
        }
        out.push(block(
            tr!("Scrobbling"),
            Some(tr!("Submit the tracks you play to Last.fm and ListenBrainz")),
            theme,
            scrobble_rows,
        ));

        div().w_full().flex().flex_col().gap_5().children(out).into_any_element()
    }

    fn begin_connect(&mut self, service: Service, window: &mut Window, cx: &mut Context<Self>) {
        match service {
            Service::LastFm => self.begin_lastfm(window, cx),
            Service::ListenBrainz => self.open_listenbrainz(window, cx),
        }
    }

    fn begin_lastfm(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.lastfm_connecting {
            return;
        }
        self.lastfm_connecting = true;
        self.lastfm_status = Some(tr!("Requesting a Last.fm authorization token..."));
        cx.notify();

        let net = self.core.net.clone();
        let scrobbler = self.core.scrobbler.clone();
        let request = self.core.net.spawn(async move { scrobbler.lastfm_request_token().await });
        let poll_scrobbler = self.core.scrobbler.clone();
        let root = self.root.clone();

        cx.spawn(async move |this, cx| {
            let outcome = request.await;
            let (token, url) = match outcome {
                Ok(Ok(pair)) => pair,
                Ok(Err(err)) => {
                    let message = format!("Last.fm: {err}");
                    let _ = this.update(cx, |this, cx| {
                        this.lastfm_connecting = false;
                        this.lastfm_status = None;
                        this.toast(message, cx);
                        cx.notify();
                    });
                    return;
                }
                Err(err) => {
                    let message = format!("Last.fm: {err}");
                    let _ = this.update(cx, |this, cx| {
                        this.lastfm_connecting = false;
                        this.lastfm_status = None;
                        this.toast(message, cx);
                        cx.notify();
                    });
                    return;
                }
            };

            cx.update(|cx| cx.open_url(&url));
            let _ = this.update(cx, |this, cx| {
                this.lastfm_status = Some(tr!("Approve access in the browser tab that just opened..."));
                cx.notify();
            });

            for _ in 0..150 {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let scrobbler = poll_scrobbler.clone();
                let ask_token = token.clone();
                let handle = net.spawn(async move { scrobbler.lastfm_finish_auth(&ask_token).await });
                if let Ok(Ok(name)) = handle.await {
                    let message = if name.is_empty() {
                        tr!("Connected to Last.fm")
                    } else {
                        tr!("Scrobbling to Last.fm as {name}", name = name)
                    };
                    let _ = this.update(cx, |this, cx| {
                        this.lastfm_connecting = false;
                        this.lastfm_status = None;
                        let root = root.clone();
                        let _ = root.update(cx, |root, cx| root.toast(message.clone(), cx));
                        cx.notify();
                    });
                    return;
                }
            }

            let _ = this.update(cx, |this, cx| {
                this.lastfm_connecting = false;
                this.lastfm_status = None;
                this.toast(tr!("Last.fm authorization timed out"), cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn open_listenbrainz(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let token = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("Paste your user token")).masked(true));
        let weak: WeakEntity<PreferencesView> = cx.entity().downgrade();
        let core = self.core.clone();
        let root = self.root.clone();
        let view = cx.new(|cx| ListenBrainzDialog::new(core, root, token, weak, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog.title(tr!("Connect ListenBrainz")).w(px(430.0)).child(view.clone()).overlay_closable(true)
        });
    }

    // -- advanced page -------------------------------------------------------

    fn advanced_page(&mut self, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        let mut out: Vec<AnyElement> = Vec::new();
        let mut troubleshooting: Vec<AnyElement> = Vec::new();

        let mut renderers: Vec<(String, String)> = Vec::new();
        renderers.push(("default".to_owned(), tr!("Default (recommended)")));
        renderers.push(("ngl".to_owned(), "NGL".to_owned()));
        renderers.push(("gl".to_owned(), tr!("Legacy GL")));
        #[cfg(not(target_os = "macos"))]
        renderers.push(("vulkan".to_owned(), "Vulkan".to_owned()));
        renderers.push(("cairo".to_owned(), tr!("Cairo (Software)")));
        let renderer_current = pref_str(&self.core, "gsk_renderer", "default");
        troubleshooting.push(choice_row(
            "pref-renderer",
            tr!("Renderer"),
            tr!("Switch if you hit GPU-related crashes. Applies on next launch."),
            renderers,
            &renderer_current,
            true,
            theme,
            cx,
            |this, key, cx| {
                this.save("gsk_renderer", json!(key), cx);
            },
        ));
        troubleshooting.push(switch_row(
            "pref-debug-logs",
            tr!("Enable Debug Logs"),
            tr!("Print diagnostic information to the terminal"),
            crate::bootstrap::debug_logs(&self.core.paths),
            true,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                crate::bootstrap::set_debug_logs(&this.core.paths, *checked);
                this.touch(cx);
            }),
        ));
        troubleshooting.push(
            div()
                .id("pref-stream-info")
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_4()
                .px_3()
                .py_3()
                .cursor_pointer()
                .hover(|s| s.bg(theme.hover))
                .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| {
                    crate::ui::stream_info::open_stream_info(&this.core, window, cx);
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(theme.fg).child(tr!("Stream Info (Debug)")))
                        .child(note(tr!("Show format, protocol and seek range of the current stream"), theme)),
                )
                .child(icon(IconName::ChevronRight, 18.0, theme.dim_fg))
                .into_any_element(),
        );
        out.push(block(tr!("Troubleshooting"), None, theme, troubleshooting));

        let reset_row = div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_4()
            .px_3()
            .py_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(theme.fg).child(tr!("Reset Polaris Player")))
                    .child(note(
                        tr!("Sign out, clear settings and caches, and run the setup again. Downloads and playlists kept on this device stay."),
                        theme,
                    )),
            )
            .child(
                Button::new("pref-reset")
                    .danger()
                    .rounded_full()
                    .label(tr!("Reset Polaris Player"))
                    .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| {
                        let weak = cx.entity().downgrade();
                        let title = tr!("Reset Polaris Player?");
                        let body = tr!(
                            "This signs you out, clears your settings and every cache, and restarts into the setup. Downloaded songs and the playlists and likes kept on this device stay."
                        );
                        let ok = tr!("Reset and Restart");
                        account_dialogs::confirm(window, cx, &title, &body, &ok, true, move |_window, cx| {
                            let _ = weak.update(cx, |this, cx| this.reset_and_restart(cx));
                        });
                    })),
            )
            .into_any_element();
        out.push(block(tr!("Reset"), None, theme, vec![reset_row]));

        div().w_full().flex().flex_col().gap_5().children(out).into_any_element()
    }

    // -- async downloads helpers ---------------------------------------------

    fn reorganize(&mut self, cx: &mut Context<Self>, deferred: &str) {
        if self.core.downloads.progress().is_some() {
            self.toast(deferred.to_owned(), cx);
            return;
        }
        self.toast(tr!("Reorganizing downloads..."), cx);
        let downloads = self.core.downloads.clone();
        let handle = self.core.net.spawn(async move { tokio::task::spawn_blocking(move || downloads.migrate_layout()).await });
        let root = self.root.clone();
        cx.spawn(async move |_this, cx| {
            let Ok(Ok((moved, errors))) = handle.await else {
                return;
            };
            let message = match (moved, errors) {
                (0, 0) => tr!("Downloads already organized"),
                (_, 0) => trn!("Reorganized {n} file(s)", "Reorganized {n} file(s)", moved),
                _ => trn!("Reorganized {n} file(s); {errors} skipped", "Reorganized {n} file(s); {errors} skipped", moved, errors),
            };
            cx.update(|cx| {
                let _ = root.update(cx, |root, cx| root.toast(message, cx));
            });
        })
        .detach();
    }

    fn pick_download_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(SharedString::from(tr!("Choose Download Folder"))),
        };
        let rx = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let picked = rx.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Ok(Ok(Some(paths))) = picked {
                    if let Some(folder) = paths.into_iter().next() {
                        this.choose_download_folder(folder, window, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn choose_download_folder(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if folder == self.core.paths.music_dir() {
            return;
        }
        if self.core.downloads.is_busy() {
            self.toast(tr!("Wait for downloads to finish first"), cx);
            return;
        }
        let count = self.core.downloads.downloaded_count();
        if count == 0 {
            self.use_download_folder(folder, cx);
            return;
        }
        let weak = cx.entity().downgrade();
        let folder_for_ok = folder.clone();
        let title = tr!("Move Your Downloads?");
        let body = trn!(
            "Polaris Player restarts to use the new folder, and playback stops. {n} downloaded song can move there, or stay where it is and no longer show in the app.",
            "Polaris Player restarts to use the new folder, and playback stops. {n} downloaded songs can move there, or stay where they are and no longer show in the app.",
            count
        );
        let ok = tr!("Move Them");
        account_dialogs::confirm(window, cx, &title, &body, &ok, false, move |_window, cx| {
            let folder = folder_for_ok.clone();
            let _ = weak.update(cx, |this, cx| this.move_downloads(folder, cx));
        });
    }

    fn use_download_folder(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.core.paths.update_prefs(|prefs| {
            prefs.insert(crate::paths::MUSIC_FOLDER_PREF.to_owned(), Value::String(folder.to_string_lossy().into_owned()));
        });
        self.touch(cx);
        self.toast(tr!("The new folder is used after a restart"), cx);
    }

    fn move_downloads(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.toast(tr!("Moving downloads..."), cx);
        let downloads = self.core.downloads.clone();
        let target = folder.clone();
        let handle = self.core.net.spawn(async move { tokio::task::spawn_blocking(move || downloads.move_folder(&target)).await });
        let root = self.root.clone();
        let core = self.core.clone();
        cx.spawn(async move |_this, cx| {
            match handle.await {
                Ok(Ok(Ok(_))) => {
                    save_pref(&core, crate::paths::MUSIC_FOLDER_PREF, Value::String(folder.to_string_lossy().into_owned()));
                    cx.update(|cx| {
                        let _ = root.update(cx, |root, cx| {
                            root.on_prefs_changed(cx);
                            root.toast(tr!("The new folder is used after a restart"), cx);
                        });
                    });
                }
                _ => {
                    cx.update(|cx| {
                        let _ = root.update(cx, |root, cx| root.toast(tr!("Could not move your downloads. Nothing was changed."), cx));
                    });
                }
            }
        })
        .detach();
    }

    fn reset_and_restart(&mut self, cx: &mut Context<Self>) {
        let client = self.core.net.client().clone();
        let handle = self.core.net.spawn(async move { client.logout().await });
        let core = self.core.clone();
        let root = self.root.clone();
        cx.spawn(async move |_this, cx| {
            let _ = handle.await;
            core.player.stop();
            let paths = &core.paths;
            let _ = std::fs::remove_file(&paths.prefs_file);
            for name in [
                "library_cache.json",
                "cache.db",
                "scrobbler.json",
                "scrobble_queue.json",
                "album_track_counts.json",
                "noseek_vids.json",
            ] {
                let _ = std::fs::remove_file(paths.data_dir.join(name));
            }
            let _ = std::fs::remove_dir_all(paths.data_dir.join("playlist_cache"));
            let _ = std::fs::remove_dir_all(&paths.cache_dir);
            tracing::info!("profile reset, relaunching");
            let launched = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).spawn()).is_ok();
            if launched {
                cx.update(|cx| cx.quit());
            } else {
                cx.update(|cx| {
                    let _ = root.update(cx, |root, cx| {
                        root.toast(tr!("Reset done. Start Polaris Player again to run the setup."), cx);
                        root.on_prefs_changed(cx);
                    });
                });
            }
        })
        .detach();
    }
}

impl Render for PreferencesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme_for(cx);
        let current_page = self.page;
        let tabs = PrefPage::ALL
            .into_iter()
            .map(|page| {
                let selected = page == current_page;
                let base = div()
                    .id(("prefs-tab", page as usize))
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.hover))
                    .on_click(cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                        this.page = page;
                        if page == PrefPage::General && this.accounts.is_empty() && !this.accounts_loading {
                            this.load_accounts(cx);
                        }
                        cx.notify();
                    }))
                    .child(icon(page.icon(), 16.0, if selected { theme.accent_text } else { theme.dim_fg }))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(if selected { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                            .child(page.title()),
                    );
                if selected {
                    base.bg(theme.selected).text_color(theme.fg).into_any_element()
                } else {
                    base.text_color(theme.dim_fg).into_any_element()
                }
            })
            .collect::<Vec<_>>();

        let sidebar = div()
            .w(px(172.0))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .bg(theme.card_bg)
            .border_r_1()
            .border_color(theme.border)
            .child(div().px_2().pb_1().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme.dim_fg).child(tr!("Preferences")))
            .children(tabs)
            .child(div().flex_1())
            .child(
                Button::new("prefs-close")
                    .secondary()
                    .rounded_full()
                    .label(tr!("Close"))
                    .on_click(cx.listener(|_this: &mut Self, _: &ClickEvent, window, cx| {
                        window.close_dialog(cx);
                    })),
            );

        let content = match self.page {
            PrefPage::General => self.general_page(&theme, cx),
            PrefPage::Appearance => self.appearance_page(&theme, cx),
            PrefPage::Lyrics => self.lyrics_page(&theme, cx),
            PrefPage::Services => self.services_page(&theme, cx),
            PrefPage::Advanced => self.advanced_page(&theme, cx),
        };

        div()
            .w_full()
            .h(px(560.0))
            .flex()
            .flex_row()
            .gap_0()
            .rounded_lg()
            .overflow_hidden()
            .border_1()
            .border_color(theme.border)
            .child(sidebar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .id("prefs-scroll")
                    .overflow_y_scrollbar()
                    .child(div().w_full().p_4().child(content)),
            )
            .into_any_element()
    }
}

// -- ListenBrainz dialog -----------------------------------------------------

struct ListenBrainzDialog {
    core: CoreRef,
    root: Entity<AppRoot>,
    token: Entity<InputState>,
    owner: WeakEntity<PreferencesView>,
    busy: bool,
    error: Option<String>,
}

impl ListenBrainzDialog {
    fn new(core: CoreRef, root: Entity<AppRoot>, token: Entity<InputState>, owner: WeakEntity<PreferencesView>, _cx: &mut Context<Self>) -> Self {
        Self {
            core,
            root,
            token,
            owner,
            busy: false,
            error: None,
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let token = self.token.read(cx).value().trim().to_owned();
        if token.is_empty() {
            self.error = Some(tr!("Enter your ListenBrainz user token."));
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();

        let scrobbler = self.core.scrobbler.clone();
        let handle = self.core.net.spawn(async move { scrobbler.listenbrainz_connect(&token).await });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = handle.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match outcome {
                    Ok(Ok(name)) => {
                        let message = if name.is_empty() {
                            tr!("Connected to ListenBrainz")
                        } else {
                            tr!("Scrobbling to ListenBrainz as {name}", name = name)
                        };
                        let root = this.root.clone();
                        let _ = root.update(cx, |root, cx| root.toast(message, cx));
                        if let Some(owner) = this.owner.upgrade() {
                            let _ = owner.update(cx, |_owner, cx| cx.notify());
                        }
                        window.close_dialog(cx);
                    }
                    Ok(Err(err)) => {
                        this.error = Some(format!("ListenBrainz: {err}"));
                        cx.notify();
                    }
                    Err(err) => {
                        this.error = Some(format!("ListenBrainz: {err}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
}

impl Render for ListenBrainzDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme_for(cx);
        let error = match &self.error {
            Some(text) => div().w_full().text_sm().text_color(theme.danger).child(text.clone()),
            None => div().w_full(),
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_3()
            .child(note(tr!("Paste the user token from your ListenBrainz settings."), &theme))
            .child(Input::new(&self.token).id("listenbrainz-token").w_full().disabled(self.busy))
            .child(
                div().w_full().flex().justify_start().child(
                    Button::new("listenbrainz-get-token")
                        .ghost()
                        .rounded_full()
                        .label(tr!("Get Your Token"))
                        .on_click(|_, _, cx| cx.open_url("https://listenbrainz.org/settings/")),
                ),
            )
            .child(error)
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("listenbrainz-cancel")
                            .secondary()
                            .rounded_full()
                            .label(tr!("Cancel"))
                            .on_click(cx.listener(|_this: &mut Self, _: &ClickEvent, window, cx| {
                                window.close_dialog(cx);
                            })),
                    )
                    .child(
                        Button::new("listenbrainz-connect")
                            .primary()
                            .rounded_full()
                            .label(tr!("Connect"))
                            .disabled(self.busy)
                            .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| {
                                this.submit(window, cx);
                            })),
                    ),
            )
    }
}

pub fn open_preferences(core: CoreRef, root: Entity<AppRoot>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| PreferencesView::new(core, root, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(tr!("Preferences"))
            .w(px(820.0))
            .child(view.clone())
            .overlay_closable(true)
    });
}
