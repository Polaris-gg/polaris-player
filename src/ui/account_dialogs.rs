//! Account, onboarding, release-notes, shortcuts, about and confirmation dialogs.
//!
//! Sign-in is handled entirely inside GPUI: the listener signs in with the
//! system browser and pastes the resulting request headers (or a JSON map, or
//! a path to a headers file) into the dialog, which feeds `YtMusic::login`.
//! No WebKit or GTK is involved.

use std::rc::Rc;
use std::sync::LazyLock;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, StyledExt as _, WindowExt as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    div, linear_color_stop, linear_gradient, px, rgb, white, AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window,
};
use serde_json::Value;

use crate::core::CoreRef;
use crate::net::ytmusic::{Account, AuthState, NetError, CHANNEL_PREF};
use crate::state::PlayerEvent;
use crate::ui::components::icon;
use crate::ui::root::AppRoot;
use crate::ui::theme::AppTheme;

const LOGIN_URL: &str = "https://accounts.google.com/ServiceLogin?ltmpl=music&service=youtube&uilel=3&passive=true&continue=https%3A%2F%2Fmusic.youtube.com%2Flibrary";
const REPO_URL: &str = "https://github.com/m-obeid/Mixtapes";
const ISSUES_URL: &str = "https://github.com/m-obeid/Mixtapes/issues";
const KOFI_URL: &str = "https://ko-fi.com/M8P12091FB";
const SPONSORS_URL: &str = "https://github.com/sponsors/m-obeid";
const RELEASES_URL: &str = "https://github.com/m-obeid/Mixtapes/releases/tag";

pub const LOGIN_SKIPPED_PREF: &str = "login_skipped";
pub const ONBOARDING_DONE_PREF: &str = "onboarding_done";
pub const SHOW_RELEASE_NOTES_PREF: &str = "show_release_notes";
pub const LAST_SEEN_VERSION_PREF: &str = "last_seen_version";
pub const SHOW_DONATION_PROMPT_PREF: &str = "show_donation_prompt";

const METAINFO: &str = include_str!("../../com.pocoguy.Muse.metainfo.xml");

// -- preference helpers ------------------------------------------------------

pub(crate) fn pref_bool(core: &CoreRef, key: &str, default: bool) -> bool {
    core.paths.read_prefs().get(key).and_then(Value::as_bool).unwrap_or(default)
}

pub(crate) fn pref_str(core: &CoreRef, key: &str, default: &str) -> String {
    core.paths.read_prefs().get(key).and_then(Value::as_str).unwrap_or(default).to_owned()
}

pub(crate) fn save_pref(core: &CoreRef, key: &str, value: Value) {
    core.paths.update_prefs(|prefs| {
        prefs.insert(key.to_owned(), value);
    });
}

fn set_login_skipped(core: &CoreRef, skipped: bool) {
    save_pref(core, LOGIN_SKIPPED_PREF, Value::Bool(skipped));
}

// -- release notes metadata --------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct Release {
    version: String,
    date: String,
    summary: String,
    items: Vec<String>,
    fixes: Vec<String>,
    details_url: Option<String>,
}

static LATEST: LazyLock<Option<Release>> = LazyLock::new(|| parse_latest(METAINFO));

fn current_version() -> &'static str {
    LATEST.as_ref().map(|r| r.version.as_str()).unwrap_or(env!("CARGO_PKG_VERSION"))
}

fn parse_latest(xml: &str) -> Option<Release> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let release = doc.descendants().find(|n| n.has_tag_name("release"))?;
    let text = |node: roxmltree::Node| {
        node.descendants()
            .filter(|n| n.is_text())
            .filter_map(|n| n.text())
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let description = release.children().find(|n| n.has_tag_name("description"));
    let summary = description.and_then(|d| d.children().find(|n| n.has_tag_name("p"))).map(text).unwrap_or_default();
    let mut lists = description.into_iter().flat_map(|d| d.children().filter(|n| n.has_tag_name("ul")));
    let entries = |list: roxmltree::Node| list.children().filter(|n| n.has_tag_name("li")).map(text).filter(|s| !s.is_empty()).collect::<Vec<_>>();
    let items = lists.next().map(entries).unwrap_or_default();
    let fixes = lists.flat_map(entries).collect();
    let details_url = release
        .children()
        .find(|n| n.has_tag_name("url") && n.attribute("type") == Some("details"))
        .and_then(|n| n.text())
        .map(|url| url.trim().to_owned());
    Some(Release {
        version: release.attribute("version")?.to_owned(),
        date: release.attribute("date").unwrap_or_default().to_owned(),
        summary,
        items,
        fixes,
        details_url,
    })
}

// -- public helpers used by the root and preferences -------------------------

pub fn onboarding_pending(core: &CoreRef) -> bool {
    let prefs = core.paths.read_prefs();
    if prefs.get(ONBOARDING_DONE_PREF).and_then(Value::as_bool).unwrap_or(false) {
        return false;
    }
    let declined = prefs.get(LOGIN_SKIPPED_PREF).and_then(Value::as_bool).unwrap_or(false);
    let fresh = !declined && matches!(core.net.client().auth_state(), AuthState::Anonymous);
    if !fresh {
        mark_onboarding_done(core);
    }
    fresh
}

pub fn mark_onboarding_done(core: &CoreRef) {
    save_pref(core, ONBOARDING_DONE_PREF, Value::Bool(true));
    mark_release_notes_seen(core);
    if matches!(core.net.client().auth_state(), AuthState::Anonymous) {
        set_login_skipped(core, true);
    }
}

pub fn release_notes_due(core: &CoreRef) -> bool {
    let prefs = core.paths.read_prefs();
    let shown = prefs.get(SHOW_RELEASE_NOTES_PREF).and_then(Value::as_bool).unwrap_or(true);
    let seen = prefs.get(LAST_SEEN_VERSION_PREF).and_then(Value::as_str).unwrap_or("");
    shown && seen != current_version()
}

pub fn mark_release_notes_seen(core: &CoreRef) {
    save_pref(core, LAST_SEEN_VERSION_PREF, Value::String(current_version().to_owned()));
}

// -- small shared element helpers --------------------------------------------

fn heading(text: impl Into<SharedString>, theme: &AppTheme) -> Div {
    div().text_size(px(20.0)).font_weight(FontWeight::BOLD).text_color(theme.fg).child(text.into())
}

fn subheading(text: impl Into<SharedString>, theme: &AppTheme) -> Div {
    div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(theme.fg).child(text.into())
}

fn body_text(text: impl Into<SharedString>, theme: &AppTheme) -> Div {
    div().text_sm().text_color(theme.fg).child(text.into())
}

fn muted_text(text: impl Into<SharedString>, theme: &AppTheme) -> Div {
    div().text_xs().line_height(px(18.0)).text_color(theme.dim_fg).child(text.into())
}

fn panel(theme: &AppTheme, children: Vec<AnyElement>) -> Div {
    div().w_full().v_flex().rounded_lg().border_1().border_color(theme.border).bg(theme.card_bg).p_3().children(children)
}

fn switch_row(
    id: &'static str,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    checked: bool,
    theme: &AppTheme,
    on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let title: SharedString = title.into();
    let subtitle: SharedString = subtitle.into();
    let has_subtitle = !subtitle.is_empty();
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
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(theme.fg).child(title))
                .when(has_subtitle, |el| el.child(div().text_xs().text_color(theme.dim_fg).child(subtitle))),
        )
        .child(Switch::new(id).checked(checked).on_change(on_change))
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

fn donate_button(id: &'static str, label: &'static str, url: &'static str) -> Button {
    Button::new(id)
        .secondary()
        .rounded_full()
        .label(label)
        .on_click(move |_, _, cx| cx.open_url(url))
}

fn donate_row() -> Div {
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .justify_center()
        .gap_2()
        .child(donate_button("donate-kofi", "Ko-fi", KOFI_URL))
        .child(donate_button("donate-sponsors", "GitHub Sponsors", SPONSORS_URL))
}

// -- login -------------------------------------------------------------------

enum LoginStep {
    Form,
    Channels(Vec<Account>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StatusKind {
    Info,
    Success,
    Error,
}

struct LoginView {
    core: CoreRef,
    root: Entity<AppRoot>,
    input: Entity<TextareaState>,
    busy: bool,
    switching: bool,
    status: Option<(StatusKind, String)>,
    step: LoginStep,
    _subs: Vec<Subscription>,
}

impl LoginView {
    fn new(core: CoreRef, root: Entity<AppRoot>, input: Entity<TextareaState>, cx: &mut Context<Self>) -> Self {
        let hub = core.hub.clone();
        let sub = cx.subscribe(&hub, |this: &mut Self, _hub, event: &PlayerEvent, cx| {
            if matches!(event, PlayerEvent::Auth) {
                cx.notify();
            }
        });
        Self {
            core,
            root,
            input,
            busy: false,
            switching: false,
            status: None,
            step: LoginStep::Form,
            _subs: vec![sub],
        }
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let input = self.input.read(cx).value().trim().to_owned();
        if input.is_empty() {
            self.status = Some((StatusKind::Error, tr!("Paste the request headers, a JSON cookie map, or a path to a file first.")));
            cx.notify();
            return;
        }
        self.busy = true;
        self.status = Some((StatusKind::Info, tr!("Signing in...")));
        cx.notify();

        let client = self.core.net.client().clone();
        let handle = self.core.net.spawn(async move { client.login(&input).await });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = handle.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match outcome {
                    Ok(Ok(info)) => {
                        set_login_skipped(&this.core, false);
                        let text = if info.name.is_empty() {
                            tr!("Signed in.")
                        } else {
                            tr!("Signed in as {name}.", name = info.name)
                        };
                        this.status = Some((StatusKind::Success, text));
                        let root = this.root.clone();
                        let _ = root.update(cx, |root, cx| root.on_signed_in(cx));

                        let client = this.core.net.client().clone();
                        let handle = this.core.net.spawn(async move { client.accounts().await });
                        cx.spawn_in(window, async move |this, cx| {
                            let accounts = handle.await;
                            let _ = this.update_in(cx, |this, window, cx| {
                                let accounts = match accounts {
                                    Ok(Ok(list)) if list.len() > 1 => list,
                                    Ok(Ok(_)) => Vec::new(),
                                    Ok(Err(err)) => {
                                        tracing::warn!(%err, "account list failed after login");
                                        Vec::new()
                                    }
                                    Err(err) => {
                                        tracing::warn!(%err, "account list task failed after login");
                                        Vec::new()
                                    }
                                };
                                if accounts.is_empty() {
                                    window.close_dialog(cx);
                                } else {
                                    this.step = LoginStep::Channels(accounts);
                                    cx.notify();
                                }
                            });
                        })
                        .detach();
                    }
                    Ok(Err(err)) => {
                        this.status = Some((StatusKind::Error, login_error_text(&err)));
                        cx.notify();
                    }
                    Err(err) => {
                        tracing::warn!(%err, "login task failed");
                        this.status = Some((StatusKind::Error, tr!("The sign-in request was cancelled. Try again.")));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn switch_channel(&mut self, page_id: Option<String>, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.switching {
            return;
        }
        if self.core.net.client().channel() == page_id {
            self.finish(window, cx);
            return;
        }
        self.switching = true;
        self.status = Some((StatusKind::Info, tr!("Switching channel...")));
        cx.notify();

        save_pref(&self.core, CHANNEL_PREF, Value::String(page_id.clone().unwrap_or_default()));
        let client = self.core.net.client().clone();
        let handle = self.core.net.spawn(async move { client.set_channel(page_id).await });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = handle.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.switching = false;
                match outcome {
                    Ok(Ok(state)) if state.is_authenticated() => {
                        this.core.net.caches().clear_library_ids();
                        let root = this.root.clone();
                        let chosen = name.clone();
                        let _ = root.update(cx, |root, cx| {
                            root.toast(tr!("Now using {name}", name = chosen), cx);
                            root.refresh_library(cx);
                        });
                        window.close_dialog(cx);
                    }
                    other => {
                        tracing::warn!(?other, "channel switch failed");
                        let root = this.root.clone();
                        let _ = root.update(cx, |root, cx| root.toast(tr!("Could not switch the channel"), cx));
                        this.status = Some((StatusKind::Error, tr!("Could not switch the channel")));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn render_form(&mut self, theme: &AppTheme, cx: &mut Context<Self>) -> Div {
        let instructions = panel(
            theme,
            vec![
                muted_text(
                    tr!("1. Click Open Sign-In Page and sign in to YouTube Music in your browser. Open DevTools → Network, reload the page, and select a request to music.youtube.com/youtubei/v1/browse."),
                    theme,
                )
                .into_any_element(),
                muted_text(
                    tr!("2. Right-click the request, choose Copy → Copy request headers, and paste them below. The block must include the Cookie header with SAPISID or __Secure-3PAPISID. User-Agent and X-Goog-AuthUser are helpful but optional."),
                    theme,
                )
                .into_any_element(),
                muted_text(
                    tr!("You can also paste a browser.json / headers_auth.json style JSON object, or the path to a saved headers file."),
                    theme,
                )
                .into_any_element(),
            ],
        );

        let status = match &self.status {
            Some((kind, text)) => {
                let color = match kind {
                    StatusKind::Info => theme.accent_text,
                    StatusKind::Success => theme.success,
                    StatusKind::Error => theme.danger,
                };
                div()
                    .id("login-status")
                    .w_full()
                    .text_sm()
                    .text_color(color)
                    .child(text.clone())
                    .into_any_element()
            }
            None => div().w_full().into_any_element(),
        };

        div()
            .w_full()
            .v_flex()
            .gap_3()
            .child(body_text(tr!("Sign in to YouTube Music to sync your library, likes and playlists."), theme))
            .child(instructions)
            .child(
                div()
                    .w_full()
                    .child(Textarea::new(&self.input).w_full().h(px(170.0)).disabled(self.busy)),
            )
            .child(status)
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        Button::new("login-open-page")
                            .secondary()
                            .rounded_full()
                            .label(tr!("Open Sign-In Page"))
                            .on_click(|_, _, cx| cx.open_url(LOGIN_URL)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("login-skip")
                                    .ghost()
                                    .rounded_full()
                                    .label(tr!("Skip"))
                                    .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| {
                                        if !this.core.net.client().is_authenticated() {
                                            set_login_skipped(&this.core, true);
                                        }
                                        this.finish(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("login-submit")
                                    .primary()
                                    .rounded_full()
                                    .label(tr!("Sign In"))
                                    .disabled(self.busy)
                                    .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| {
                                        this.submit(window, cx);
                                    })),
                            ),
                    ),
            )
    }

    fn render_channels(&mut self, accounts: Vec<Account>, theme: &AppTheme, cx: &mut Context<Self>) -> Div {
        let current = self.core.net.client().channel();
        let rows = accounts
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
                    .id(("login-channel-row", ix))
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.hover))
                    .child(avatar(&display_name, 32.0, theme))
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
                    .on_click(cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| {
                        this.switch_channel(page_id.clone(), click_name.clone(), window, cx);
                    }));
                let row = if selected {
                    base.bg(theme.selected).child(icon(IconName::Check, 18.0, theme.accent_text))
                } else {
                    base.child(div().size(px(18.0)))
                };
                row.into_any_element()
            })
            .collect::<Vec<_>>();

        let status = match &self.status {
            Some((kind, text)) => {
                let color = match kind {
                    StatusKind::Info => theme.accent_text,
                    StatusKind::Success => theme.success,
                    StatusKind::Error => theme.danger,
                };
                div().w_full().text_sm().text_color(color).child(text.clone())
            }
            None => div().w_full(),
        };

        div()
            .w_full()
            .v_flex()
            .gap_3()
            .child(subheading(tr!("Which Channel?"), theme))
            .child(body_text(
                tr!("Your Google account has more than one channel. Pick the one whose library Mixtapes should show. You can change this later under Preferences."),
                theme,
            ))
            .child(panel(theme, rows))
            .child(status)
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .child(
                        Button::new("login-channel-done")
                            .primary()
                            .rounded_full()
                            .label(tr!("Continue"))
                            .disabled(self.switching)
                            .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| {
                                this.finish(window, cx);
                            })),
                    ),
            )
    }
}

impl Render for LoginView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = crate::ui::theme::theme_for(cx);
        let channels = match &self.step {
            LoginStep::Form => None,
            LoginStep::Channels(accounts) => Some(accounts.clone()),
        };
        match channels {
            Some(accounts) => self.render_channels(accounts, &theme, cx).into_any_element(),
            None => self.render_form(&theme, cx).into_any_element(),
        }
    }
}

fn login_error_text(err: &NetError) -> String {
    match err {
        NetError::InvalidAuth(message) => {
            if message.to_ascii_lowercase().contains("cookie") {
                tr!("No Cookie header was found. Paste the full request headers from a music.youtube.com request, including the Cookie header, or a headers file path.")
            } else {
                tr!("The server did not accept the session. Check the Cookie header and try again.")
            }
        }
        NetError::Transport(_) => tr!("Network error while signing in. Check your connection and try again."),
        NetError::Io(_) => tr!("Could not read that file."),
        NetError::Json(_) => tr!("That JSON could not be read. Paste a flat object of header names and string values."),
        NetError::Http { status, message } => tr!("Sign-in failed (HTTP {status}): {message}", status = status, message = message),
        _ => tr!("Sign-in failed: {err}", err = err),
    }
}

pub fn open_login(core: CoreRef, root: Entity<AppRoot>, window: &mut Window, cx: &mut App) {
    let input = cx.new(|cx| {
        TextareaState::new(window, cx)
            .rows(8)
            .placeholder("cookie: __Secure-3PAPISID=...; SAPISID=...\nuser-agent: ...\n\nor paste {\"Cookie\": \"...\"}, or a path to headers_auth.json / browser.json")
    });
    let view = cx.new(|cx| LoginView::new(core.clone(), root, input, cx));
    let close_core = core.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let close_core = close_core.clone();
        dialog
            .title(tr!("Sign in to YouTube Music"))
            .w(px(560.0))
            .child(view.clone())
            .overlay_closable(true)
            .on_close(move |_, _, _| {
                if !close_core.net.client().is_authenticated() {
                    set_login_skipped(&close_core, true);
                }
            })
    });
}

// -- onboarding --------------------------------------------------------------

struct OnboardingView {
    core: CoreRef,
    root: Entity<AppRoot>,
    step: usize,
    _subs: Vec<Subscription>,
}

impl OnboardingView {
    fn new(core: CoreRef, root: Entity<AppRoot>, cx: &mut Context<Self>) -> Self {
        let hub = core.hub.clone();
        let sub = cx.subscribe(&hub, |this: &mut Self, _hub, event: &PlayerEvent, cx| {
            if matches!(event, PlayerEvent::Auth) {
                cx.notify();
            }
        });
        Self {
            core,
            root,
            step: 0,
            _subs: vec![sub],
        }
    }

    fn save(&mut self, key: &str, value: Value, cx: &mut Context<Self>) {
        save_pref(&self.core, key, value);
        let root = self.root.clone();
        let _ = root.update(cx, |root, cx| root.on_prefs_changed(cx));
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        mark_onboarding_done(&self.core);
        window.close_dialog(cx);
    }

    fn render_welcome(&mut self, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .w_full()
            .h_full()
            .v_flex()
            .items_center()
            .justify_center()
            .gap_4()
            .child(div().size(px(76.0)).rounded_full().bg(theme.selected).flex().items_center().justify_center().child(icon(IconName::Music, 38.0, theme.accent_text)))
            .child(heading(tr!("Welcome to Mixtapes"), theme))
            .child(div().max_w(px(340.0)).text_center().child(muted_text(
                tr!("A modern YouTube Music player with downloads, lyrics and scrobbling. Let's get you set up."),
                theme,
            )))
            .child(div().h(px(12.0)))
            .child(
                Button::new("onboarding-start")
                    .primary()
                    .rounded_full()
                    .label(tr!("Get Started"))
                    .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, _, cx| {
                        this.step = 1;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("onboarding-skip-setup")
                    .ghost()
                    .rounded_full()
                    .label(tr!("Skip Setup"))
                    .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| {
                        this.close(window, cx);
                    })),
            )
            .into_any_element()
    }

    fn render_account(&mut self, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        let signed_name = match self.core.net.client().auth_state() {
            AuthState::Authenticated(info) => Some(info.name),
            _ => None,
        };
        let mut col = div()
            .w_full()
            .h_full()
            .v_flex()
            .items_center()
            .justify_center()
            .gap_4()
            .child(icon(IconName::CircleUser, 56.0, theme.accent_text))
            .child(heading(tr!("Your YouTube Music Account"), theme))
            .child(div().max_w(px(360.0)).text_center().child(muted_text(
                tr!("Sign in for your library, likes, playlists and uploads. Without an account you still get search, radio, downloads, and playlists and likes kept on this device."),
                theme,
            )));
        if let Some(name) = signed_name {
            let label = if name.is_empty() { tr!("Signed in") } else { tr!("Signed in as {name}", name = name) };
            col = col
                .child(panel(theme, vec![body_text(label, theme).into_any_element()]))
                .child(
                    Button::new("onboarding-account-continue")
                        .primary()
                        .rounded_full()
                        .label(tr!("Continue"))
                        .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, _, cx| {
                            this.step = 2;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("onboarding-account-switch")
                        .ghost()
                        .rounded_full()
                        .label(tr!("Sign in with a Different Account"))
                        .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| {
                            crate::ui::account_dialogs::open_login(this.core.clone(), this.root.clone(), window, cx);
                        })),
                );
        } else {
            col = col
                .child(
                    Button::new("onboarding-account-signin")
                        .primary()
                        .rounded_full()
                        .label(tr!("Sign in with Google"))
                        .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| {
                            crate::ui::account_dialogs::open_login(this.core.clone(), this.root.clone(), window, cx);
                        })),
                )
                .child(
                    Button::new("onboarding-account-skip")
                        .ghost()
                        .rounded_full()
                        .label(tr!("Continue Without an Account"))
                        .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, _, cx| {
                            this.step = 2;
                            cx.notify();
                        })),
                );
        }
        col.child(
            Button::new("onboarding-account-back")
                .ghost()
                .label(tr!("Back"))
                .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, _, cx| {
                    this.step = 0;
                    cx.notify();
                })),
        )
        .into_any_element()
    }

    fn render_settings(&mut self, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        let discord = pref_bool(&self.core, "discord_rpc_enabled", true);
        let scrobble = pref_bool(&self.core, "scrobble_enabled", true);
        let accent = pref_bool(&self.core, "dynamic_accent", false);
        let blur = pref_bool(&self.core, "blurred_background", false);
        let notes = pref_bool(&self.core, SHOW_RELEASE_NOTES_PREF, true);

        let discord_row = switch_row(
            "onboarding-discord",
            tr!("Discord Rich Presence"),
            tr!("Show what you're listening to on your Discord profile"),
            discord,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                let on = *checked;
                this.save("discord_rpc_enabled", Value::Bool(on), cx);
                this.core.discord.set_enabled(on);
            }),
        );
        let scrobble_row = switch_row(
            "onboarding-scrobble",
            tr!("Scrobbling"),
            tr!("Submit your plays to Last.fm or ListenBrainz. Connect an account under Preferences."),
            scrobble,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                let on = *checked;
                this.save("scrobble_enabled", Value::Bool(on), cx);
                this.core.scrobbler.set_enabled(on);
            }),
        );
        let accent_row = switch_row(
            "onboarding-accent",
            tr!("Dynamic Cover Color"),
            tr!("Match the accent color to the cover of the playing song"),
            accent,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                this.save("dynamic_accent", Value::Bool(*checked), cx);
            }),
        );
        let blur_row = switch_row(
            "onboarding-blur",
            tr!("Blurred Cover Background"),
            tr!("Use the cover as a blurred window background"),
            blur,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                this.save("blurred_background", Value::Bool(*checked), cx);
            }),
        );
        let notes_row = switch_row(
            "onboarding-notes",
            tr!("Release Notes After Updates"),
            tr!("Open what's new once for each new version"),
            notes,
            theme,
            cx.listener(|this: &mut Self, checked: &bool, _, cx| {
                this.save(SHOW_RELEASE_NOTES_PREF, Value::Bool(*checked), cx);
            }),
        );

        div()
            .w_full()
            .h_full()
            .v_flex()
            .gap_4()
            .child(
                div()
                    .w_full()
                    .v_flex()
                    .items_center()
                    .gap_1()
                    .child(heading(tr!("A Few Settings"), theme))
                    .child(muted_text(tr!("Each of these lives under Preferences too."), theme)),
            )
            .child(
                div()
                    .id("onboarding-settings-scroll")
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(panel(theme, vec![discord_row, scrobble_row, accent_row, blur_row, notes_row])),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        Button::new("onboarding-settings-back")
                            .ghost()
                            .rounded_full()
                            .label(tr!("Back"))
                            .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, _, cx| {
                                this.step = 1;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("onboarding-settings-continue")
                            .primary()
                            .rounded_full()
                            .label(tr!("Continue"))
                            .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, _, cx| {
                                this.step = 3;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_done(&mut self, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .w_full()
            .h_full()
            .v_flex()
            .items_center()
            .justify_center()
            .gap_4()
            .child(icon(IconName::CircleCheck, 60.0, theme.success))
            .child(heading(tr!("You're All Set"), theme))
            .child(div().max_w(px(360.0)).text_center().child(muted_text(
                tr!("Preferences, keyboard shortcuts and the release notes are in the main menu."),
                theme,
            )))
            .child(
                Button::new("onboarding-done-start")
                    .primary()
                    .rounded_full()
                    .label(tr!("Start Listening"))
                    .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| {
                        this.close(window, cx);
                    })),
            )
            .child(div().h(px(8.0)))
            .child(div().max_w(px(340.0)).text_center().child(muted_text(
                tr!("Mixtapes is free. If you like it, you can support my work."),
                theme,
            )))
            .child(donate_row())
            .into_any_element()
    }
}

impl Render for OnboardingView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = crate::ui::theme::theme_for(cx);
        let page = match self.step {
            0 => self.render_welcome(&theme, cx),
            1 => self.render_account(&theme, cx),
            2 => self.render_settings(&theme, cx),
            _ => self.render_done(&theme, cx),
        };
        div().w_full().h(px(500.0)).p_6().child(page).into_any_element()
    }
}

pub fn open_onboarding(core: CoreRef, root: Entity<AppRoot>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| OnboardingView::new(core.clone(), root, cx));
    let close_core = core.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let close_core = close_core.clone();
        dialog
            .title(tr!("Welcome"))
            .w(px(460.0))
            .child(view.clone())
            .overlay_closable(true)
            .on_close(move |_, _, _| {
                mark_onboarding_done(&close_core);
            })
    });
}

// -- release notes -----------------------------------------------------------

struct ReleaseNotesView {
    core: CoreRef,
    release: Release,
    show_donation: bool,
}

impl ReleaseNotesView {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        mark_release_notes_seen(&self.core);
        window.close_dialog(cx);
    }
}

impl Render for ReleaseNotesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = crate::ui::theme::theme_for(cx);
        let release = &self.release;
        let mut notes: Vec<AnyElement> = Vec::new();
        notes.push(
            div()
                .w_full()
                .text_center()
                .text_size(px(20.0))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.fg)
                .child(tr!("What's New in {version}?", version = release.version))
                .into_any_element(),
        );
        if !release.date.is_empty() {
            notes.push(
                div()
                    .w_full()
                    .text_center()
                    .child(muted_text(tr!("Released on {date}", date = release.date), &theme))
                    .into_any_element(),
            );
        }
        if !release.summary.is_empty() {
            notes.push(div().w_full().text_sm().text_color(theme.fg).child(release.summary.clone()).into_any_element());
        }
        for (title, entries) in [(tr!("Changes"), &release.items), (tr!("Fixes"), &release.fixes)] {
            if entries.is_empty() {
                continue;
            }
            let mut list = div().w_full().v_flex().gap_1().pl_2();
            for entry in entries {
                list = list.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap_2()
                        .child(div().flex_none().text_sm().text_color(theme.dim_fg).child("•"))
                        .child(div().flex_1().min_w_0().text_sm().text_color(theme.fg).child(entry.clone())),
                );
            }
            notes.push(div().w_full().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(theme.fg).child(title).into_any_element());
            notes.push(list.into_any_element());
        }
        notes.push(
            div()
                .w_full()
                .text_sm()
                .text_color(theme.fg)
                .child(tr!("Thanks for reading, and have a great day!"))
                .into_any_element(),
        );

        let address = release
            .details_url
            .clone()
            .unwrap_or_else(|| format!("{RELEASES_URL}/{}", release.version));
        let full_notes = Button::new("release-full-notes")
            .secondary()
            .rounded_full()
            .label(tr!("Full Release Notes"))
            .icon(icon(IconName::ExternalLink, 14.0, theme.fg))
            .on_click(move |_, _, cx| cx.open_url(&address));

        let scroll = div()
            .id("release-notes-scroll")
            .w_full()
            .max_h(px(350.0))
            .overflow_y_scroll()
            .child(div().w_full().v_flex().gap_3().pr_2().children(notes));

        let mut column = div()
            .w_full()
            .v_flex()
            .gap_3()
            .child(scroll)
            .child(div().w_full().flex().justify_center().child(full_notes));

        if self.show_donation {
            let banner = div()
                .w_full()
                .rounded_lg()
                .p_4()
                .v_flex()
                .items_center()
                .gap_2()
                .bg(linear_gradient(
                    135.0,
                    linear_color_stop(rgb(0x613583), 0.0),
                    linear_color_stop(rgb(0x9141ac), 1.0),
                ))
                .child(
                    div()
                        .w_full()
                        .text_center()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .text_color(white())
                        .child(tr!("This version of Mixtapes was made possible by users like you!")),
                )
                .child(
                    div()
                        .w_full()
                        .text_center()
                        .text_xs()
                        .text_color(white().opacity(0.92))
                        .child(tr!("I love making Mixtapes and my other projects, but I can't do it without help. Support my work with a donation:")),
                )
                .child(donate_row());
            column = column.child(banner);
        }

        column
            .child(
                div().w_full().flex().justify_end().child(
                    Button::new("release-close")
                        .primary()
                        .rounded_full()
                        .label(tr!("Close"))
                        .on_click(cx.listener(|this: &mut Self, _: &ClickEvent, window, cx| {
                            this.close(window, cx);
                        })),
                ),
            )
            .into_any_element()
    }
}

pub fn open_release_notes(core: CoreRef, window: &mut Window, cx: &mut App) {
    let Some(release) = LATEST.as_ref().cloned() else {
        return;
    };
    let show_donation = pref_bool(&core, SHOW_DONATION_PROMPT_PREF, true);
    let view = cx.new(|_| ReleaseNotesView {
        core: core.clone(),
        release,
        show_donation,
    });
    let close_core = core.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let close_core = close_core.clone();
        dialog
            .title(tr!("What's New"))
            .w(px(592.0))
            .child(view.clone())
            .overlay_closable(true)
            .on_close(move |_, _, _| {
                mark_release_notes_seen(&close_core);
            })
    });
}

// -- shortcuts ---------------------------------------------------------------

fn key_cap(keys: &str, theme: &AppTheme) -> Div {
    div()
        .flex_none()
        .px_2()
        .py_0p5()
        .rounded(px(6.0))
        .border_1()
        .border_color(theme.border)
        .bg(theme.card_bg)
        .text_xs()
        .text_color(theme.fg)
        .child(keys.to_owned())
}

fn shortcut_section(title: String, rows: Vec<(String, &'static str)>, theme: &AppTheme) -> AnyElement {
    let rows = rows
        .into_iter()
        .map(|(label, keys)| {
            div()
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_3()
                .px_3()
                .py_1p5()
                .child(div().text_sm().text_color(theme.fg).child(label))
                .child(key_cap(keys, theme))
                .into_any_element()
        })
        .collect::<Vec<_>>();
    div()
        .w_full()
        .v_flex()
        .gap_2()
        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(theme.dim_fg).child(title))
        .child(panel(theme, rows))
        .into_any_element()
}

pub fn open_shortcuts(window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, cx| {
        let theme = crate::ui::theme::theme(cx);
        let mut general: Vec<(String, &'static str)> = vec![
            (tr!("Preferences"), "Ctrl+,"),
            (tr!("Keyboard Shortcuts"), "Ctrl+?  /  Ctrl+/"),
            (tr!("Refresh"), "F5  /  Ctrl+R"),
            (tr!("Go Back / Close Search"), "Escape"),
            (tr!("Quit"), "Ctrl+Q"),
        ];
        #[cfg(target_os = "macos")]
        {
            general.push((tr!("Close Window"), "Ctrl+W"));
            general.push((tr!("Minimize"), "Ctrl+M"));
        }
        let playback: Vec<(String, &'static str)> = vec![
            (tr!("Play / Pause"), "Space"),
            (tr!("Open / Close Player"), "Ctrl+E"),
        ];
        let search: Vec<(String, &'static str)> = vec![(tr!("Search"), "Ctrl+F")];
        dialog.title(tr!("Keyboard Shortcuts")).w(px(520.0)).child(
            div()
                .w_full()
                .v_flex()
                .gap_4()
                .p_1()
                .child(shortcut_section(tr!("General"), general, &theme))
                .child(shortcut_section(tr!("Playback"), playback, &theme))
                .child(shortcut_section(tr!("Search"), search, &theme)),
        )
    });
}

// -- about -------------------------------------------------------------------

pub fn open_about(_core: &CoreRef, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, cx| {
        let theme = crate::ui::theme::theme(cx);
        let version = current_version();
        let icon_block = div()
            .size(px(72.0))
            .rounded_full()
            .bg(theme.selected)
            .flex()
            .items_center()
            .justify_center()
            .child(icon(IconName::Music, 36.0, theme.accent_text));
        let github = Button::new("about-github")
            .secondary()
            .rounded_full()
            .label("GitHub")
            .on_click(|_, _, cx| cx.open_url(REPO_URL));
        let issues = Button::new("about-issues")
            .secondary()
            .rounded_full()
            .label(tr!("Report an Issue"))
            .on_click(|_, _, cx| cx.open_url(ISSUES_URL));
        let kofi = Button::new("about-kofi")
            .secondary()
            .rounded_full()
            .label("Ko-fi")
            .on_click(|_, _, cx| cx.open_url(KOFI_URL));
        dialog.title(tr!("About Mixtapes")).w(px(460.0)).child(
            div()
                .w_full()
                .v_flex()
                .items_center()
                .gap_3()
                .p_2()
                .child(icon_block)
                .child(div().text_size(px(22.0)).font_weight(FontWeight::BOLD).text_color(theme.fg).child("Mixtapes"))
                .child(div().text_sm().text_color(theme.dim_fg).child(tr!("by POCOGuy")))
                .child(div().text_xs().text_color(theme.dim_fg).child(tr!("Version {version}", version = version)))
                .child(
                    div()
                        .max_w(px(360.0))
                        .text_center()
                        .text_sm()
                        .text_color(theme.fg)
                        .child(tr!("A modern, Linux-first YouTube Music player with downloads, lyrics and scrobbling.")),
                )
                .child(div().flex().flex_row().flex_wrap().justify_center().gap_2().child(github).child(issues).child(kofi))
                .child(div().text_xs().text_color(theme.dim_fg).child("GPL-3.0-or-later"))
                .child(div().text_xs().text_color(theme.dim_fg).child("© 2026 POCOGuy")),
        )
    });
}

// -- confirmation ------------------------------------------------------------

pub fn confirm(
    window: &mut Window,
    cx: &mut App,
    title: &str,
    body: &str,
    ok_label: &str,
    destructive: bool,
    on_ok: impl Fn(&mut Window, &mut App) + 'static,
) {
    let title = title.to_owned();
    let body = body.to_owned();
    let ok_label = ok_label.to_owned();
    let on_ok: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(on_ok);
    window.open_dialog(cx, move |dialog, _, cx| {
        let title = title.clone();
        let body = body.clone();
        let ok_label = ok_label.clone();
        let on_ok = on_ok.clone();
        let theme = crate::ui::theme::theme(cx);
        let ok_button = if destructive {
            Button::new("confirm-ok").danger().rounded_full().label(ok_label)
        } else {
            Button::new("confirm-ok").primary().rounded_full().label(ok_label)
        };
        dialog
            .title(title)
            .w(px(420.0))
            .child(div().w_full().pb_2().text_sm().text_color(theme.dim_fg).child(body))
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label(tr!("Cancel"))))
                    .child(DialogAction::new().child(ok_button)),
            )
            .on_ok(move |_, window, cx| {
                on_ok(window, cx);
                true
            })
            .overlay_closable(true)
    });
}
