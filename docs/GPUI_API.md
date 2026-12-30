# GPUI 0.3 + gpui-kit 1.2 + gpui-component 1.2 — API Cheat Sheet

Read from the downloaded sources (`~/.cargo/registry/src/index.crates.io-*/`):
`gpui-0.3.0`, `gpui-kit-1.2.0`, `gpui-component-1.2.0`, `gpui-base-1.2.0`, `gpui-kit-assets-1.2.0`,
`gpui-pre-macros-0.3.16`. Everything below is copied/adapted from those crates or their tests/examples.

> Application depends on **`gpui-kit = "1"` only** (features default = `gpui-pre`, `component`, `assets`, `x11`, `web-threads`).
> `gpui_kit::*` re-exports `gpui::*`. `gpui_kit::component` = `gpui-component`, `gpui_kit::base` = `gpui-base`,
> `gpui_kit::assets` = `gpui-kit-assets`, `gpui_kit::platform` = `gpui_platform`, `gpui_kit::prelude` = gpui prelude.
> `gpui_kit::actions!` is the kit's own macro so `#[derive(Action)]` resolves without a `gpui` crate dependency.

## 0. Import recipe

```rust
use gpui_kit::*;                 // div, px, App, Window, Context, Entity, Styled, ParentElement, ...
use gpui_kit::prelude::*;        // traits: Render, IntoElement, Styled, StatefulInteractiveElement, FluentBuilder, ...
// component traits are NOT in the prelude; import the ones you call:
use gpui_kit::component::{
    ActiveTheme as _,            // cx.theme()
    Sizable as _,                // .small()/.large()/.xsmall()/.with_size()
    Disableable,                 // .disabled(bool)
    Selectable,                  // .selected(bool)
    WindowExt as _,              // window.open_dialog / push_notification / open_sheet ...
    h_flex, v_flex,              // div().h_flex()/v_flex() also via StyledExt
    button::{Button, ButtonVariants as _},
    input::{Input, InputState, InputEvent},
};
```

`use gpui_kit::prelude::*;` + `use gpui_kit::*;` together is fine (same items). If only one: `use gpui_kit::*;` does not bring `Styled`/`ParentElement`/`FluentBuilder` traits? It does bring `Styled`, `ParentElement`, `IntoElement`, `Render` (gpui root re-exports `styled::*`, `element::*`) and FluentBuilder is `gpui::util::FluentBuilder` re-exported at root (`gpui-0.3.0/src/gpui.rs:137 pub use util::{FutureExt, Timeout}` is NOT FluentBuilder; FluentBuilder is only in `prelude`, so import `use gpui_kit::prelude::FluentBuilder as _;` or `use gpui_kit::prelude::*;` for `.when/.map`).

## 1. Bootstrapping, assets, windows

### 1.1 main (gpui-kit-1.2.0/src/lib.rs doc, examples/data_table_workflows.rs)

```rust
use gpui_kit::*;

fn main() {
    gpui_kit::application()                       // -> gpui::Application (gpui_platform::application)
        .with_assets(MyAssets)                    // impl AssetSource (or gpui_kit::assets::Assets)
        .run(|cx: &mut App| {
            gpui_kit::init(cx);                   // theme + base + all component inits; call once first
            // cx.activate(true);                 // bring app to foreground (initially, or in build closure)
            let bounds = Bounds::centered(None, size(px(1000.), px(700.)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions { title: Some("Mixtapes".into()), ..Default::default() }),
                    window_min_size: Some(size(px(720.), px(480.))),
                    app_id: Some("com.pocoguy.Muse".into()),
                    window_background: WindowBackgroundAppearance::Opaque,
                    ..Default::default()
                },
                cx,
                |window, cx| cx.new(|cx| AppView::new(window, cx)),
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
```

* `Application::with_assets(self, impl AssetSource) -> Self` (app.rs:271), `.run<F: FnOnce(&mut App)>(self, F)` (app.rs:317).
* `gpui_kit::init(cx: &mut App)` = `gpui_component::init` (theme, global state, root, input, dialog, sheet, list, notification, popover, menu, table, tooltip, ...). Call before `open_window`.
* `gpui_kit::open_window<V: Render>(options, cx, build: impl FnOnce(&mut Window, &mut App) -> Entity<V>)
  -> Task<Result<(AnyWindowHandle, Entity<V>)>>` (gpui-kit src/lib.rs). It mounts `gpui_kit::base::Root` around your view (required for dialog/sheet/notification). Task resolves when open; `.detach_and_log_err(cx)` or `.detach()`; dropping a pending task cancels the open. Inside async code call inside `cx.update(|cx| ...)`. `gpui_kit::open_window` does **not** set a title; set `titlebar`.
* Raw `cx.open_window(options, |window, cx| cx.new(...))` (app.rs:1768) returns `Task<anyhow::Result<WindowHandle<V>>>` and has NO Root wrapper (dialogs/notifications won't work). Prefer `gpui_kit::open_window`.
* `App::quit(&self)` (app.rs:1456): `cx.quit()`. `App::activate(&self, ignoring_other_apps: bool)` (app.rs:1830).
* `App::on_window_closed(self: &App, on_closed: impl FnMut(&mut App, WindowId) + 'static) -> Subscription` (app.rs:3132). Example pattern (examples/on_window_close_quit.rs):
  ```rust
  cx.on_window_closed(|cx, _window_id| { if cx.windows().is_empty() { cx.quit(); } }).detach();
  ```
* `WindowOptions` fields (gpui-0.3.0/src/platform.rs:2829, default at :3020): `window_bounds: Option<WindowBounds>`, `titlebar: Option<TitlebarOptions>`, `focus: bool (true)`, `show: bool (true)`, `kind: WindowKind::Normal`, `is_movable: bool`, `app_owns_titlebar_drag: bool`, `inactive_frame_interval/low_power_frame_interval/thermal_frame_interval: Option<Duration>`, `is_resizable: bool`, `is_minimizable: bool`, `display_id: Option<DisplayId>`, `window_background: WindowBackgroundAppearance`, `app_id: Option<String>`, `window_min_size: Option<Size<Pixels>>`, `window_decorations: Option<WindowDecorations>`, `icon: Option<Arc<image::RgbaImage>>` (X11; needs `image` crate), `tabbing_identifier`, `use_display_p3`.
* `Bounds`: `Bounds::centered(None, size(px(w), px(h)), cx)`, `Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) }`. `WindowBounds::{Windowed(Bounds<Pixels>), Maximized(..), Fullscreen(..)}`.
* `TitlebarOptions { title: Option<SharedString>, appears_transparent: bool, traffic_light_position: Option<Point<Pixels>> }`. `WindowBackgroundAppearance::{Opaque, Transparent, Blurred, MicaBackdrop, MicaAltBackdrop}` (window-level only; no per-element backdrop blur exists). `WindowKind::{Normal, PopUp, AnchoredPopup(..), ...}`.
* `fn main()` must run on the main thread; `Application::run` blocks until quit.
* Window runtime ops: `window.set_window_title(&str)` (window.rs:3737), `window.remove_window()` (:3039), `window.resize(Size<Pixels>)` (:3582), `window.focus(&FocusHandle, &mut App)` (:3061), `window.window_handle() -> AnyWindowHandle` (:3026), `window.viewport_size()`, `window.bounds()`.

### 1.2 Custom AssetSource (own SVGs + gpui-kit fallback)

`AssetSource` (gpui-0.3.0/src/assets.rs:11):
```rust
pub trait AssetSource: 'static + Send + Sync {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<std::borrow::Cow<'static, [u8]>>>;
    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>>;
}
```
Adapted from gpui-kit-assets-1.2.0/examples/extra_assets.rs:

```rust
use gpui_kit::{AssetSource, Result, SharedString};
use std::borrow::Cow;

struct MyAssets;

const MY_ICONS: &[(&str, &[u8])] = &[
    ("icons/logo.svg",  include_bytes!("../assets/icons/logo.svg")),
    ("icons/vinyl.svg", include_bytes!("../assets/icons/vinyl.svg")),
];

impl AssetSource for MyAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = MY_ICONS.iter().find(|(p, _)| *p == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        // fallback to the 101 bundled component icons (icons/play.svg, icons/search.svg, ...)
        match gpui_kit::assets::Assets.load(path) {
            Ok(found) => Ok(found),
            Err(_) => Ok(None), // Assets::load returns Err for unknown paths; report "absent" instead
        }
    }
    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(MY_ICONS.iter().map(|(p, _)| SharedString::from(*p)).filter(|p| p.starts_with(path)));
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}
```
* Bundled asset paths live under `icons/...` (`gpui-kit-assets-1.2.0/tests/icons.rs`: `IconName::Accessibility.path() == "icons/accessibility.svg"`). Default `Assets` embeds only `default-icons.txt` (101 icons: play, pause, heart, search, settings, ...). `gpui_kit::assets::AllAssets` embeds all 1,818 Lucide icons (~1 MiB binary). `gpui_kit::assets::icon_assets!(ExtraIcons, [Music, ListMusic]);` generates a source borrowing selected Lucide SVGs from static storage (compose it like `MyAssets` above, per README).
* `Path::new(...)`, `SharedUri`, etc. are not used for SVG icons: `svg().path(p)` and `Icon` look up `p` verbatim in the app's `AssetSource::load` (via `cx.svg_renderer()` / `SvgRenderer`), caching by path. `Icon` logs a debug warning and renders blank if the source returns `None`/missing (gpui-component/src/icon.rs:113).
* `gpui_component::set_icon_resolver(cx, |path, cx| Some(new_path))` (icon.rs:96) remaps every path-based icon at draw time; call `cx.refresh_windows()` after.
* Fonts: GPUI's svg text can use `fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf` / `fonts/lilex/Lilex-Regular.ttf` from the asset source; app UI fonts are set through `Theme.font_family` / `window` text styles (`.font_family("Inter")`), and must be installed on the system or added via `cx.text_system().add_fonts(vec![...])`.

## 2. Entities, views, events, focus, actions, async

### 2.1 Entities

* `Entity<T>` strong handle (`Clone`), `WeakEntity<T>` (`entity.downgrade()`, `.upgrade() -> Option<Entity<T>>`). `EntityId` via `.entity_id()`.
* Create: `let state = cx.new(|cx| MyState::new(cx));` — `AppContext::new` for `&mut App`/`Context<T>`/`AsyncApp`; needs `Window`? use `cx.new(|cx| InputState::new(window, cx))` inside a closure that has `window`.
* Read: `entity.read(cx) -> &T` (panics if borrowed); `entity.read_with(cx, |t, cx| ...)`.
* Update: `entity.update(cx, |this, cx| { this.x += 1; cx.notify(); })` (panics if missing/borrowed; `Context<T>` also implements `AppContext`). `entity.update_in(window, |this, window, cx| ...)` where `window: &mut WindowContext`/`&mut AsyncWindowContext`/`&mut VisualTestContext` (VisualContext). `weak.update(cx, ..) -> Result<R>`, `weak.update_in(cx, ..) -> Result<R>`.
* Views: `impl Render for MyView { fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement }`. Render is called when `cx.notify()` (or a parent re-renders) marks the entity dirty.
* `cx.notify()` inside `Context<T>` (self); `cx.entity()` -> `Entity<T>`; `cx.weak_entity()`; `cx.entity_id()`.

### 2.2 Callbacks, observe, subscribe, events

```rust
struct Player { track: Option<Track>, volume: f32 }
impl Player {
    fn new(cx: &mut Context<Self>) -> Self {
        let _ = cx.observe(&some_entity, |this, observed, cx| { /* observed.notify() ran */ cx.notify(); });
        let _ = cx.subscribe(&input_state, |this, state, event: &InputEvent, cx| match event {
            InputEvent::Change => { let q = state.read(cx).value(); /* ... */ cx.notify(); }
            InputEvent::PressEnter { .. } => { /* submit */ }
            _ => {}
        });
        Self { track: None, volume: 1.0 }
    }
}
// element callbacks: cx.listener adapts (&Event, &mut Window, &mut App) to (&mut Self, &Event, &mut Window, &mut Context<Self>)
Button::new("play").on_click(cx.listener(|this, _: &ClickEvent, window, cx| { this.toggle(); cx.notify(); }))
div().on_click(cx.listener(|this, ev: &ClickEvent, _, cx| { cx.stop_propagation(); /* ... */ }))
```
* `Context::listener<E>(&self, impl Fn(&mut T, &E, &mut Window, &mut Context<T>)) -> impl Fn(&E, &mut Window, &mut App)` (gpui-0.3.0/src/app/context.rs:241). Type annotation on the event param is often needed (`|this, _: &ClickEvent, _, cx|`); for `Checkbox::on_change(cx.listener(|this, checked, _, cx| { this.flag = *checked; .. }))` inference works from the builder signature.
* `Context::observe(&mut self, &Entity<W>, impl FnMut(&mut T, Entity<W>, &mut Context<T>)) -> Subscription` (context.rs:63); `observe_in(..., &mut Window, ...)`; `observe_self`. `Subscription` unsubscribes on drop; store in a `_subscriptions: Vec<Subscription>` field, or `.detach()` to keep forever.
* Events: `impl EventEmitter<MyEvent> for MyView {}` (trait from gpui root). Emit: `cx.emit(MyEvent);`. Subscribe: `cx.subscribe(&emitter, |this, emitter, evt: &MyEvent, cx| ...)`; `cx.subscribe_in(&emitter, window, |this, emitter, evt, window, cx| ...)` (context.rs:336).
* `Subscription` (gpui/src/subscription.rs:262): `.detach()`, `Subscription::join(a, b)`.
* Forward-compat: `cx.on_release(|this, cx| ...)`, `cx.on_app_quit(...)`.

### 2.3 Async / timers

```rust
// Entity-scoped task (weak self). Must be stored in a field (Task<()>) or detached.
let task = cx.spawn(async move |this, cx: &mut AsyncApp| {
    loop {
        cx.background_executor().timer(std::time::Duration::from_millis(250)).await; // BackgroundExecutor::timer(Duration) -> Task<()>
        let ok = this.update(cx, |this, cx| { this.poll(); cx.notify(); }).is_ok();
        if !ok { break; }
    }
});
// task.detach();  // fire-and-forget; dropping a Task cancels it

// With a window (current entity's window):
let task = cx.spawn_in(window, async move |this, cx| {   // cx: AsyncWindowContext
    cx.background_executor().timer(Duration::from_secs(1)).await;
    let _ = this.update_in(cx, |this, window, cx| { this.tick(window, cx); });
});

// App-level task: cx.spawn(async move |cx: &mut AsyncApp| { ... }) on App; or cx.background_executor().spawn(async { ... })
// AsyncApp: .update(|cx| ...), .spawn(), .background_executor(), .open_window(...) (async_context.rs:148).
// TaskExt: task.detach(); task.detach_and_log_err(cx) (Task<Result<T,E>>, requires Result output).
```
* `cx.background_executor().timer(d).await` is the sleep (`impl BackgroundExecutor::timer(duration) -> Task<()>`); `window.spawn(cx, async |cx| ...)` on Window (window.rs:3417); `cx.defer(|cx| ...)` (App, end of effect cycle), `cx.defer_in(window, |this, window, cx| ...)` (entity), `window.defer(cx, |window, cx| ...)`, `cx.on_next_frame(window, |this, window, cx| ...)`.
* Do not block the UI thread; CPU-heavy work goes on `cx.background_executor().spawn(...)` (future must be `Send + 'static`), result gets back to UI via `cx.spawn` + channel/await or `this.update`.

### 2.4 Focus & keyboard

```rust
struct Player { focus: FocusHandle }
impl Player { fn new(cx: &mut Context<Self>) -> Self { Self { focus: cx.focus_handle() } } }
impl Focusable for Player { fn focus_handle(&self, _: &App) -> FocusHandle { self.focus.clone() } } // gpui::Focusable (window.rs:728)

impl Render for Player {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "space" { this.toggle(); cx.stop_propagation(); }
            }))
            .on_action(cx.listener(|this, _: &PlayPause, _window, cx| { this.toggle(); cx.notify(); }))
    }
}
```
* `window.focus(&self.focus, cx)`; `self.focus.focus(window, cx)` (FocusHandle::focus); `cx.focus_handle()` on `Context<T>`; `cx.focus_handle().tab_stop(true)` (or `.tab_index(i)`). `FocusHandle::is_focused(&Window)`. `Window::focused(cx)`, `window.focus_next(cx)`, `window.blur(cx)`.
* Actions: `gpui_kit::actions!(mixtapes, [PlayPause, NextTrack, Quit]);` (or `actions!([Foo]);`, optional attrs/visibility inside the list). Then register & handle:
  ```rust
  fn bind(cx: &mut App) {
      cx.bind_keys([
          KeyBinding::new("space", PlayPause, Some("Player")),
          KeyBinding::new("cmd-q", Quit, None),   // also "ctrl-q", "secondary-q" only via KeyBinding::load
      ]);   // KeyBinding::new(keystrokes: &'static str, action: impl Action, context: Option<&str>) (keymap/binding.rs:35)
      cx.on_action(|_: &Quit, cx: &mut App| cx.quit());   // app-global fallback (bubble phase, app.rs:3014)
  }
  ```
  Per-element: `.on_action(cx.listener(|this, _: &PlayPause, window, cx| ...))` on any element inside a view with `.track_focus(&handle)` (or `.key_context("Player")`). Context strings match the focused element's key contexts (component widgets add e.g. `"Input"`, `"Dialog"`; `DataTable` adds `"DataTable"` — see `KeyBinding::new("f2", EditQuantity, Some("OrderTable > DataTable"))` in data_table_workflows.rs). `cx.bind_keys` takes `impl IntoIterator<Item = KeyBinding>` on `App` (no window-level bind_keys in 0.3; bind once at startup).
  KeyDownEvent fields: `keystroke: Keystroke` (`.key: String`, `.modifiers: Modifiers { control, shift, alt, platform, function }`), `is_held`, `prefer_character_input`. `ev.keystroke.modifiers.modified()`.

### 2.5 Opening a second window & updating across windows

```rust
// Window A: keep handles in fields
struct AppState { player: Entity<Player>, now_playing: Option<Entity<NowPlaying>> }

fn open_now_playing(&mut self, cx: &mut Context<Self>) {
    let player = self.player.clone();
    let build = move |window: &mut Window, cx: &mut App| {
        let view = cx.new(|cx| NowPlaying::new(player.clone(), window, cx)); // gets Entity<Player>
        view
    };
    gpui_kit::open_window(WindowOptions { titlebar: Some(...), ..Default::default() }, cx, build)
        .detach_and_log_err(cx);
}
// inside NowPlaying: subscribe to the shared Player entity directly
let sub = cx.subscribe(&player, |this, player, _: &TrackChanged, cx| { this.track = player.read(cx).track.clone(); cx.notify(); });
// pushing updates into the other window:
self.player.update(cx, |player, cx| { player.toggle(); cx.notify(); });          // updates every subscriber, both windows re-render
// if you need the other window's `Window` (e.g. focus, dialogs):
// store `AnyWindowHandle` (Copy) from gpui_kit::open_window's resolved (handle, view), then:
handle.update(cx, |_any_view, window, cx| { entity.update(cx, |e, cx| { /* uses window */ }); }).ok();
// AnyWindowHandle::update(self, &mut C, impl FnOnce(AnyView, &mut Window, &mut App)) -> Result<R> (window.rs:8580)
// WindowHandle::<V>::update(&self, &mut C, impl FnOnce(&mut V, &mut Window, &mut Context<V>)) (window.rs:8450)
```
`gpui_kit::open_window` resolves to `(AnyWindowHandle, Entity<V>)`: `cx.spawn(async move |cx| { let (handle, view) = opening.await?; ... }).detach_and_log_err(cx)` — call `opening` inside `cx.update(|cx| ...)` or capture before spawning. An entity can be re-hosted in a new window by moving its `Entity` into the build closure (`examples/move_entity_between_windows.rs`).

## 3. Styling (gpui 0.3 core)

All methods are on `Styled` (gpui-0.3.0/src/styled.rs and macros in gpui-pre-macros-0.3.16/src/styles.rs). Tailwind-scale tokens: `0, 0p5, 1, 1p5, 2, 2p5, 3, 3p5, 4, 5, 6, 7, 8, 9, 10, 11, 12, 16, 20, 24, 32, 40, 48, 56, 64` (`*_1` = 0.25rem = 4px at 16px rem).

```rust
div()
    .id("root")                         // required for stateful/hover/click/scroll/track_focus (ElementId)
    .relative()                         // or .absolute()
    .flex().flex_col().gap_2().items_center().justify_between().flex_1()   // or .h_flex()/.v_flex()
    .size_full().w(px(320.)).h(px(64.)).w_full().min_w_0().max_w(px(420.)).size(px(48.))
    .p_4().px_3().py_2().pt(px(6.)).m_2().mt_1().mx_auto()   // p/px/py/pt/pr/pb/pl, m/mt/mr/mb/ml/mx/my; values: Length/DefiniteLength (px, relative, rems, %)
    .absolute().top_2().right_2().bottom_0().left(px(8.)).inset_0()
    .rounded_md().rounded_lg().rounded_full().rounded(px(10.))    // rounded_{none,sm,md,lg,xl,2xl,3xl,full} + corner variants rounded_t_*, rounded_tl_*
    .border_1().border_color(hsla(0., 0., 1., 0.08)).border_dashed()
    .shadow_md().shadow_lg().shadow(vec![BoxShadow::new(px(0.), px(4.), hsla(0., 0., 0., 0.15)).blur_radius(px(12.))])  // shadow_{2xs,xs,sm,md,lg,xl,2xl,none}
    .bg(rgb(0x1b1b1f)).bg(rgba(0xffffff14)).bg(hsla(0.6, 0.2, 0.2, 1.)).bg(linear_gradient(135., linear_color_stop(red(), 0.), linear_color_stop(blue(), 1.)))
    .opacity(0.6).hover(|s| s.bg(rgba(0xffffff10)))       // hover state (needs .id)
    .active(|s| s.opacity(0.8))                           // pressed state (needs .id)
    .focus(|s| s.border_color(cx.theme().ring))           // needs .track_focus or id + focusable
    .group("track").group_hover("track", |s| s.opacity(1.))  // parent: .group("track"); child: .group_hover("track", |s| ...)
    .cursor_pointer().cursor_grab().cursor_default()
    .overflow_hidden().overflow_y_scroll().overflow_x_scroll().overflow_scroll()   // scroll variants require .id
    .child("text").children(items.into_iter().map(|x| div().child(x)))
```
* Colors: `rgb(0xRRGGBB) -> Rgba`, `rgba(0xRRGGBBAA) -> Rgba`, `hsla(h, s, l, a) -> Hsla` (h/s/l/a in 0..1, const fn, gpui/src/color.rs:424), `Hsla::opacity(f32)`, `Hsla::alpha(a)`, named `gpui::white()/black()/red()/blue()/green()/yellow()/transparent_black()/transparent_white()`. Any `Rgba`/`Hsla` coerces into `Hsla` for `.text_color`/`.border_color`; `.bg` accepts `impl Into<Background>` (solid or gradient).
* Gradients: only **linear** gradients exist (2 stops): `linear_gradient(angle_deg, linear_color_stop(color, 0.0..1.0), linear_color_stop(color, 1.0))` -> `Background`; `.color_space(ColorSpace::Oklab)` optional. `pattern_slash(color, width, interval)`, `checkerboard(color, size)`, `solid_background(color)`. **No radial gradient, no per-element backdrop blur / CSS filter.**
* Text: `.text_xs()/.text_sm()/.text_base()/.text_lg()/.text_xl()` or `.text_size(px(13.))`, `.text_color(hsla)`, `.font_weight(FontWeight::SEMIBOLD)` (consts `FontWeight::BOLD/SEMIBOLD/MEDIUM/NORMAL`), `.font_family("Inter")`, `.line_height(px(18.))`, `.italic()`, `.underline()`, `.text_center()`, `.truncate()` (nowrap+ellipsis+overflow hidden), `.line_clamp(2)` (multi-line ellipsis), `.text_ellipsis_start()/.text_ellipsis_middle()`, `.whitespace_nowrap()`. `.child(...)` accepts `&str`, `String`, `SharedString`, `format!(...)`, or any `impl IntoElement`.
* `linear_gradient` example: `div().rounded_xl().bg(linear_gradient(45., linear_color_stop(gpui::red(), 0.), linear_color_stop(gpui::blue(), 1.)).color_space(ColorSpace::Oklab))` (examples/gradient.rs).
* Opacity: `.opacity(f32)` (element subtree). `.invisible()`/`.visible()`.
* Animations: `use gpui_kit::AnimationExt as _;` then
  ```rust
  svg().path(icon).with_animation(
      "spin",                                         // unique ElementId (state key)
      Animation::new(Duration::from_secs(2)).repeat().with_easing(bounce(ease_in_out)), // or .with_easing(ease_in_out) / linear/quadratic/heartbeat
      |svg, delta| svg.with_transformation(Transformation::rotate(percentage(delta))),   // delta 0..1 (0..=1 -> 0..=2π)
  )
  ```
  `Animation::new(duration)` one-shot; `.repeat()`, `.repeat_synced()`, `.with_easing(fn(f32)->f32)`, `.with_max_fps(f32)`, `.with_steps(usize)`; `.with_animations(id, vec![...], |el, ix, delta| ...)`; springs: `.with_spring(id, SpringAnimation::new(SpringConfig::new(stiffness, damping, mass)), |el, value| ...)`. Respects reduced motion automatically. For custom continuous animation use the same `with_animation(..., Animation::new(d).repeat(), ...)` on a `canvas`/div.
* `canvas` (gpui-0.3.0/src/elements/canvas.rs):
  ```rust
  canvas(
      move |bounds, _window, _cx| { /* prepaint: measure, return state */ bounds.size.width },
      move |bounds, width, window, _cx| {
          // paint in window coordinates; bounds.origin is absolute window pos
          let bar = Bounds { origin: bounds.origin + point(px(0.), px(8.)), size: size(px(width * 0.5), px(4.)) };
          window.paint_quad(quad(bar, px(2.), cx_color, px(0.), transparent_black(), BorderStyle::Solid));
          let mut pb = PathBuilder::stroke(px(2.)); pb.move_to(p1); pb.line_to(p2);
          if let Ok(path) = pb.build() { window.paint_path(path, gpui::white()); }
      },
  ).size_full()
  ```
  `quad(bounds, corner_radii, background, border_widths, border_color, border_style) -> PaintQuad` (window.rs:8848), `fill(bounds, bg)`, `outline(bounds, color, style)`; `PaintQuad` builder-ish methods `.corner_radii(..)`, `.border_widths(..)`, `.border_color(..)`, `.background(..)`, `.border_style(..)` (call on the window: `window.paint_quad(q)`). `PathBuilder::{stroke(width_px), fill()}` + `.move_to/.line_to/.curve_to/.cubic_bezier_to/.arc_to/.add_polygon/.close/.dash_array(&[px(4.), px(2.)])/.build() -> Result<Path>`. `window.paint_layer(|window| { ... })` groups paint ops. Paint callbacks must not mutate entity state (no `cx`); use `cx.listener`-driven state and prepaint to read it.
* `h_flex()`/`v_flex()` free fns (gpui-base/src/styled.rs:39): `h_flex()` = `div().flex().flex_row().items_center()`; `v_flex()` = `div().flex().flex_col()` (no cross-axis alignment — children stretch). `.h_flex()/.v_flex()` methods on `StyledExt` come from `gpui_kit::component::StyledExt` / `gpui_kit::base::StyledExt`.

## 4. gpui-component 1.2 widgets

Init: `gpui_kit::init(cx)`. Theme: read colors with `cx.theme()` (`ActiveTheme` trait, works on `App` and `Context<T>`); `Theme` derefs to `ThemeColor`: `.background .foreground .primary .primary_foreground .primary_hover .secondary .muted .muted_foreground .accent .border .input .ring .popover .popover_foreground .sidebar .sidebar_foreground .sidebar_accent .sidebar_border .danger .success .warning .info .list_hover .list_active .tab .tab_active .table .table_even .table_hover .skeleton .scrollbar_thumb .slider_bar .slider_thumb .title_bar .status_bar ...` (all `Hsla`; see `src/theme/theme_color.rs:61`). Non-color fields: `theme.radius: Pixels`, `theme.font_family: SharedString`, `theme.font_size: Pixels`, `theme.shadow: bool`, `theme.mode: ThemeMode`, `theme.tokens` (gradient-capable `Background` per token via `theme.tokens.popover`, `.primary`, `.sidebar`, `.slider_bar`, ...). `DismissEvent` fields? `gpui_kit::DismissEvent` (gpui root) is the unit event components emit on close.

```rust
use gpui_kit::component::{Theme, ThemeMode, ActiveTheme as _};
Theme::change(ThemeMode::Dark, None, cx);                     // runtime switch; rebuilds tokens, refreshes every window
Theme::update(cx, |theme| { theme.colors.primary = my_hsla; theme.radius = px(10.); }); // edit + sync + refresh
cx.observe_global::<Theme>(|cx| cx.refresh_windows());        // optional hook
```
(`Theme::global(cx)`, `Theme::is_dark()`, `Theme::sync_system_appearance(None, cx)`; `theme::init` sets Light at startup.)

### 4.1 Buttons, Icon, Label

```rust
use gpui_kit::component::button::{Button, ButtonVariants as _};
Button::new("play")                       // id: impl Into<ElementId>
    .primary()                            // .secondary() .danger() .warning() .success() .info() .ghost() .link() .text() .outline()
    .label("Play")                        // impl Into<SharedString>; omit label => icon-only button
    .icon(IconName::Play)                 // impl Into<ButtonIcon> (IconName, Icon, SharedString path, IconNamed)
    .outline()                            // bordered variant
    .rounded(ButtonRounded::Large)        // or px(8.)
    .small() .xsmall() .large()           // Sizable trait
    .compact()                            // reduced padding
    .loading(self.loading)                // shows Spinner, disables clicks
    .disabled(!can_play)                  // Disableable trait
    .selected(is_active)                  // Selectable trait (toggles fill)
    .tooltip("Play / Pause")              // impl Into<SharedString>
    .tooltip_with_action("Quit", &Quit, None)   // show binding in tooltip
    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| { ... }))   // Fn(&ClickEvent, &mut Window, &mut App)
    .on_hover(|hovered: &bool, _, _| ...)
    .track_focus(&self.focus)             // optional caller-owned FocusHandle (enter/space activates)
```
`Button` also implements `Into<AnyElement>`, `DropdownMenu` (`.dropdown_menu(|menu, window, cx| ...)`, see 4.7) and `.on_click` accepts plain closures too (`|_, _, _| ...`). `ButtonVariants` trait needed for `.primary()/.ghost()/...`; `Sizable` for `.small()`; `Disableable` for `.disabled()`; `Selectable` for `.selected()`.

```rust
use gpui_kit::component::{Icon, Label, IconName as LegacyIconName};
use gpui_kit::assets::IconName;                 // full Lucide catalog (IconName::Play, ::Pause, ::Music, ::Search ...)
Icon::new(IconName::Play)                       // Icon::new(impl Into<Icon>); also `Icon::new(IconName::Search)` from assets
    .size(px(18.)) .text_color(cx.theme().foreground)   // Styled + Sizable (.small()/.large()/.xsmall())
Icon::empty().data(SVG_BYTES)                   // raw SVG bytes, no asset path (see 5)
IconName::Play.path()                           // -> SharedString "icons/play.svg" (inherent + IconNamed trait)

Label::new("Track title")                       // impl Into<SharedString>; supports .text_sm()/.text_color(..)/.truncate() via Styled
    .secondary("Artist")                        // dimmed trailing text
    .masked(false)                              // password-style masking
    .selectable(true)                           // text selection
    .highlights("Track")                        // highlight matches in blue
```
`IconName::Play` and other `IconName`s can be used directly as children (`impl IntoElement`); inside components expecting `impl Into<Icon>` they convert too (`From<T: IconNamed> for Icon`). `gpui_kit::component::IconName` is the legacy 101-icon enum (`IconName::Search` etc.), both accepted.

### 4.2 Input / Textarea / Editor (state-driven, IME + selection built in)

```rust
use gpui_kit::component::input::{Input, InputState, InputEvent};
struct SearchBar { query: Entity<InputState>, _subs: Vec<Subscription> }

impl SearchBar {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx)
            .placeholder("Search library")            // impl Into<SharedString>
            .default_value(""));                      // initial value; other builders: .masked(true), .validate(|s, cx| ...)
        let sub = cx.subscribe(&query, |this: &mut Self, state, event: &InputEvent, cx| match event {
            InputEvent::Change => { let text = state.read(cx).value(); /* filter */ cx.notify(); }
            InputEvent::PressEnter { secondary, shift } => { /* submit */ }
            InputEvent::Focus | InputEvent::Blur => {}
        });
        Self { query, _subs: vec![sub] }
    }
}
// render:
Input::new(&self.query)                 // &Entity<InputState>
    .id("search")                       // element id for tests/a11y (default = state entity id)
    .w(px(260.))
    .cleanable(true)                    // clear (×) button when non-empty
    .prefix(IconName::Search)           // impl IntoElement
    .suffix(div().child("⌘K"))          // impl IntoElement
    .bordered(true).focus_bordered(true)
    .appearance(true)
    .disabled(false).readonly(false)
    .mask_toggle()                      // password eye toggle (with .masked(true) state)
    .aria_label("Search")
```
* `InputState` = `gpui_base::input::InputState` (re-exported); `InputState::new(window: &mut Window, cx: &mut Context<Self>)`. Read value in handlers: `state.read(cx).value() -> SharedString`. Set from outside: `input.update(cx, |state, cx| state.set_value("x", window, cx))`. Focus: `input.update(cx, |state, cx| state.focus(window, cx))` (`InputBaseState::focus(&self, window, cx)`, base/state.rs:1977) or `let h = input.read(cx).focus_handle().clone(); h.focus(window, cx)` (`focus_handle(&self) -> &FocusHandle`, base/state.rs:803). Read placeholder: `input.read(cx).placeholder()`.
* There are **no** `.on_change/.on_enter/.on_submit` builders on `Input`/`InputState`; subscribe to `InputEvent::{Change, PressEnter { secondary, shift }, Focus, Blur}` as above (`InputState: EventEmitter<InputEvent>`). `.submit_on_enter(true)` on the state makes Enter emit `PressEnter` and keep text (default for single-line). `TextareaState::new(window, cx).rows(4)` + `Textarea::new(&state)`, `EditorState::new(window, cx)` + `Editor::new(&state)` (same event type). `InputState`/`TextareaState`/`EditorState` are entities; keep them alive in your view or they reset.

### 4.3 Checkbox, Switch, Radio, Slider

```rust
use gpui_kit::component::{checkbox::Checkbox, switch::Switch, radio::{Radio, RadioGroup}, slider::{Slider, SliderState, SliderEvent, SliderValue}};
Checkbox::new("shuffle").label("Shuffle").checked(self.shuffle).disabled(false)
    .on_change(cx.listener(|this, checked: &bool, _, cx| { this.shuffle = *checked; cx.notify(); }));   // Fn(&bool, &mut Window, &mut App)
Switch::new("notifications").checked(self.on).label("Notifications").on_change(cx.listener(|this, v, _, cx| { this.on = *v; cx.notify(); }));
Radio::new("r1").label("Deezer").checked(self.radio == 1).on_click(cx.listener(|this, _, _, cx| { this.radio = 1; cx.notify(); }));
RadioGroup::vertical("plan").selected_index(Some(self.plan)).children([Radio::new("free").label("Free"), Radio::new("pro").label("Pro")])
    .on_change(cx.listener(|this, ix: &usize, _, cx| { this.plan = *ix; cx.notify(); }));
// Slider: state entity + events (no on_change builder)
let volume = cx.new(|_| SliderState::new().min(0.).max(100.).step(1.).default_value(70.));
cx.subscribe(&volume, |this, state, event: &SliderEvent, cx| match event {
    SliderEvent::Change(v) | SliderEvent::Release(v) => { this.volume = v.start(); cx.notify(); }   // SliderValue::Single(f32)/Range(f32,f32), .start()/.end()
});
Slider::new(&self.volume).horizontal().disabled(false).w(px(140.));
```
`Checkbox`/`Switch`/`Radio` implement `Sizable` (`.small()`), `Disableable`, `Styled`; `Radio` has no `Disableable` impl in 1.2 (`Radio::new(..).disabled(true)` is an inherent builder). `Slider` is `Styled`.

### 4.4 Select / Combobox

```rust
use gpui_kit::component::{IndexPath, select::{Select, SelectState, SelectEvent, SearchableVec}, combobox::{Combobox, ComboboxState, ComboboxEvent}};
// single select:
let output = cx.new(|cx| SelectState::new(SearchableVec::new(vec!["Speakers", "Headphones"]), Some(IndexPath::new(0)), window, cx));
Select::new(&self.output).id("output").title_prefix("Output: ").w(px(220.)).cleanable(true).placeholder("Choose…").disabled(false);
cx.subscribe(&output, |this, state, event: &SelectEvent<SearchableVec<&str>>, cx| {
    if let SelectEvent::Confirm(Some(v)) = event { this.output = v.to_string(); cx.notify(); }
});
cx.subscribe(&output, |_, _, _: &DismissEvent, _| { /* closed (Esc/outside/blur/confirm) */ });
// multi-select combobox:
let filters = cx.new(|cx| ComboboxState::new(SearchableVec::new(vec!["FLAC", "MP3", "WAV"]), vec![], window, cx).multiple(true).searchable(true));
Combobox::new(&self.filters).placeholder("Formats").cleanable(true);
cx.subscribe(&filters, |this, _, event: &ComboboxEvent<SearchableVec<&str>>, cx| { /* Change(Vec<Value>) | Confirm(Vec<Value>) */ });
```
`SelectState::new(delegate, selected_index: Option<IndexPath>, window, cx)`, `ComboboxState::new(delegate, selected_indices: Vec<IndexPath>, window, cx)`; `SearchableVec::new(vec)` implements `SearchableListDelegate` for `&'static str`/`String`/`SharedString` items (`SearchableVec<SearchableGroup<T>>` for groups). `SelectState` emits `SelectEvent<D>::Confirm(Option<Value>)` + `DismissEvent`; `ComboboxState` emits `ComboboxEvent<D>::Change(Vec<Value>)` and `Confirm(Vec<Value>)`. Programmatic: `state.update(cx, |s, cx| s.set_selected_value(Some("Speakers"), window, cx))` (see `select.rs:363`), `set_items(items, window, cx)`, `s.selected_value()`, `s.focus(window, cx)`.

### 4.5 Tabs

```rust
use gpui_kit::component::tab::{Tab, TabBar};
TabBar::new("library-tabs").selected_index(self.tab).children([Tab::new().label("Albums"), Tab::new().label("Artists").icon(IconName::User)])
    .on_click(cx.listener(|this, ix: &usize, _, cx| { this.tab = *ix; cx.notify(); }))
    .pill() /* or .outline() .segmented() .underline() .folder() */ .small();
```
`Tab::new().label(..).icon(..).disabled(..)`; `TabBar::children(impl IntoIterator<Item = impl Into<Tab>>)`. Content switching is yours (`match self.tab { ... }`). `TabBar` supports `.on_reorder`, `.context_menu`, `.menu(true)`, `.track_scroll(&ScrollHandle)`.

### 4.6 Tooltip, Popover, HoverCard

```rust
use gpui_kit::component::{popover::Popover, tooltip::Tooltip, hover_card::HoverCard};
Popover::new("speed-popover")
    .trigger(Button::new("speed").label("Speed"))          // any IntoElement
    .content(|_state, _window, _cx| div().p_3().child("Popover body"))   // Fn(&mut PopoverState, &mut Window, &mut Context<PopoverState>) -> E
    .anchor(Anchor::TopLeft).arrow(true);                  // or .open(bool) + .on_open_change(|&bool, _, _|) controlled
HoverCard::new("help").trigger(Button::new("help").label("?")).open_delay(Duration::from_millis(200)).content(|_, _, _| div().child("text"));
Tooltip::new("Plain tooltip").action(&PlayPause, Some("Player"))      // rendered via Tooltip::new(..).build(window, cx) -> AnyView; attached on components' `.tooltip("...")` (Button, Checkbox, Switch, Radio, Clipboard, ...)
```
For an arbitrary element the public attach path is a component's `.tooltip("...")` (Button/Checkbox/Switch/Radio/Clipboard) or `Popover`/`HoverCard`; the generic `ManagedTooltipExt` trait is `pub(crate)` in 1.2.

### 4.7 Menus: ContextMenu, PopupMenu, DropdownMenu

```rust
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem, ContextMenuExt as _, DropdownMenu as _};
actions!(mixtapes, [PlayPause, RemoveTrack]);
// right-click context menu on any element with an id (adds ContextMenuExt to InteractiveElement):
div().id("track-row").context_menu(cx.listener(|this, menu: PopupMenu, window, cx| {
    menu.menu("Play now", Box::new(PlayPause))
        .menu_with_icon("Remove", IconName::Trash, Box::new(RemoveTrack))
        .menu_with_check("Shuffle", this.shuffle, Box::new(ToggleShuffle))
        .separator()
        .item(PopupMenuItem::new("Custom").on_click(|_, _, _| { ... }))
        .submenu("More", window, cx, |menu, _, _| menu.menu("Clear queue", Box::new(ClearQueue)))
}))
// dropdown anchored to a Button:
Button::new("more").label("More").dropdown_menu(|menu, window, cx| {
    menu.menu("Play", Box::new(PlayPause)).menu_with_disabled("Unavailable", Box::new(X), true).submenu("More", window, cx, |m, _, _| m.menu("A", Box::new(A)))
});
PopupMenu::build(window, cx, |menu, _, _| menu.menu("Play", Box::new(PlayPause)))   // -> Entity<PopupMenu> (open manually via window.open_popup?) — normally use the two forms above
```
Signatures: `ContextMenuExt::context_menu(self, f: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static)` (menu/context_menu.rs:90); `DropdownMenu::dropdown_menu(self, f: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static)` (menu/dropdown_menu.rs:14). `PopupMenu` builders: `.menu(label, Box<dyn Action>)`, `.menu_with_enable(label, action, bool)`, `.menu_with_disabled(label, action, bool)`, `.menu_with_check(label, bool, action)`, `.menu_with_icon(label, icon, action)`, `.menu_element(action, |menu_item, window, cx| ...)`, `.item(PopupMenuItem)`, `.separator()`, `.submenu(label, window, cx, |menu, window, cx| ...)`, `.label(..)`, `.link(label, href)`, `.scrollable(bool)`, `.max_h(px(..))`, `.min_w(px(..))`, `.action_context(FocusHandle)`. Actions listed in a menu dispatch through the focused element's `on_action` handlers (so the view with the menu needs `.track_focus`/`on_action`; or use `PopupMenuItem::on_click`). Menu actions are dispatched after the menu dismisses to the element that opened it.

### 4.8 Dialog, AlertDialog, Sheet, Notification (need `WindowExt` + root; gpui_kit::open_window provides it)

```rust
use gpui_kit::component::{WindowExt as _, dialog::{Dialog, DialogFooter, DialogAction}, notification::Notification, AlertDialog};
// in an on_click handler with `window: &mut Window, cx: &mut App`:
let draft = cx.new(|cx| InputState::new(window, cx).placeholder("Rename playlist"));   // create state BEFORE opening
window.open_dialog(cx, move |dialog, _, _| {
    dialog.title("Rename").w(px(360.)).child(Input::new(&draft).id("rename-input"))
        .footer(DialogFooter::new().child(DialogAction::new().child(Button::new("ok").label("Save").primary())))
        .on_ok(|_, _window, _cx| true)            // Fn(&ClickEvent, &mut Window, &mut App) -> bool; false keeps dialog open
        .on_cancel(|_, _, _| true)
        .overlay_closable(true)                   // .close_button(true) .centered() .keyboard(true)
});
```
Better validated flow from `gpui-kit/tests/integration/overlays.rs:35`:
```rust
let draft = self.draft.clone(); let saved = self.saved.clone();
window.open_dialog(cx, move |dialog, _, _| {
    let draft = draft.clone(); let saved = saved.clone();
    dialog.title("Edit profile").child(Input::new(&draft).id("name"))
        .footer(DialogFooter::new().child(DialogAction::new().child(Button::new("ok").label("Save"))))
        .on_ok(move |_, window, cx| {
            if draft.read(cx).value().is_empty() { return false; }
            let value = draft.read(cx).value();
            saved.update(cx, |input, cx| input.set_value(value, window, cx));
            window.push_notification(Notification::new().message("Profile saved").autohide(false), cx);
            true
        })
});
```
* `WindowExt` (gpui-component/src/window_ext.rs:13): `open_dialog<F: Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static>(&mut self, cx, build) -> DialogId`; `close_dialog(&mut self, cx)`; `close_dialog_by_id(id, cx)`; `close_all_dialogs(cx)`; `has_active_dialog(cx)`; `active_dialog(cx) -> Option<DialogId>`; `open_alert_dialog(cx, |alert, _, _| alert.warning().title(..).description(..).show_cancel(true))`; `open_sheet(cx, |sheet, _, _| sheet.title("Inspector").child("Details"))` (right side) / `open_sheet_at(Placement::Right, cx, ..)`; `has_active_sheet(cx)`; `close_sheet(cx)`; `push_notification(note, cx)`; `remove_notification::<T>(cx)` / `remove_notification1::<T>(key, cx)`; `clear_notifications(cx)`; `notifications(cx)`; `focused_input(cx) -> Option<AnyInputState>`.
* Dialogs/sheets builders are **render closures** — they may re-run on layer rebuild; never call `cx.new(...)` inside them, create entities (inputs) before and capture handles. `open_dialog` initially focuses the dialog shell; focus content only on first builder call (guard with `Cell<bool>`).
* `Dialog::new(cx: &mut App)` (dialog.rs:445) — usually built by `open_dialog`. Builders: `.title(impl IntoElement + 'static)`, `.child/children` (ParentElement), `.footer(impl IntoElement)`, `.content(|dialog_content, window, cx| ...)`, `.w(px(..))`/`.width(..)`, `.max_w(..)`, `.centered()`, `.overlay(bool)`, `.overlay_closable(bool)`, `.close_button(bool)`, `.on_ok(Fn(&ClickEvent, &mut Window, &mut App) -> bool)`, `.on_cancel(...)`, `.on_close(Fn(&ClickEvent, &mut Window, &mut App))`, `.button_props(DialogButtonProps)`, `.entrance(DialogEntrance)`. `AlertDialog` (component re-export, same methods) variants via `.warning()/.danger()/.success()/.info()` + `.description(..)` + `.show_cancel(bool)`.
* `Sheet::new(window, cx)`; `.title(impl IntoElement + 'static)`, `.footer(...)`, `.child`, `.size(impl Into<DefiniteLength>)`, `.resizable(bool)`, `.overlay(bool)`, `.overlay_closable(bool)`, `.on_close(Fn(&ClickEvent, &mut Window, &mut App))`; emits `DismissEvent`; close with `window.close_sheet(cx)`.
* Notifications: `Notification::new().message("Saved").title("Library").info()/success()/warning()/error()` (or `Notification::info("...")`), `.icon(IconName::Check)`, `.autohide(true/false)`, `.timeout(Some(Duration))`, `.closable(bool)`, `.placement(Anchor::TopRight)` (default TopRight; others TopLeft/TopCenter/BottomLeft/BottomCenter/BottomRight/LeftCenter/RightCenter), `.id::<T>()` / `.id1::<T>(key)` for dedupe/removal, `.on_click(...)`, `.on_close(...)`, `.action(|_, window, cx| ...)`, `.delivery(..)` (in-app/system). `window.push_notification(Notification::info("...").autohide(true), cx)` from any `(&mut Window, &mut App)` handler. Settings global: `NotificationSettings` in `Theme.notification` (placement, max_items, width, margins).

### 4.9 Lists, tables, scroll, resizable, sidebar, title bar, misc

```rust
// gpui-component List (styled, stateful, variable-height, selection):
use gpui_kit::component::list::{List, ListState, ListDelegate};
struct Tracks { items: Vec<Track> }
impl ListDelegate for Tracks {
    type Item = gpui_kit::component::list::ListItem;                 // or any Selectable + IntoElement
    fn items_count(&self, _section: usize, _: &App) -> usize { self.items.len() }
    fn render_item(&mut self, ix: IndexPath, window: &mut Window, cx: &mut Context<ListState<Self>>) -> Option<Self::Item> {
        let track = self.items.get(ix.row)?.clone();
        Some(ListItem::new(ix)
            .child(Label::new(track.title))
            .selected(ix.row == 0)
            .on_click(cx.listener(move |list, _, _, cx| { /* select */ })))
    }
    fn set_selected_index(&mut self, ix: Option<IndexPath>, _window: &mut Window, _cx: &mut Context<ListState<Self>>) { /* store */ }
}
let list = cx.new(|cx| ListState::new(Tracks { items }, window, cx).searchable(false));   // builders: .multiple(bool), .searchable(bool), .selectable(bool)
List::new(&self.list).w_full().h_full();                    // ListState methods: selected_index(), set_selected_index(ix, window, cx), scroll_to_item(ix, ScrollStrategy, window, cx)? see list.rs:710, delegate(), delegate_mut()
```
GPUI core lists (much lighter for a track table):
```rust
use gpui_kit::{uniform_list, UniformListScrollHandle, ScrollStrategy, list, ListState, ListAlignment};
uniform_list("tracks", self.tracks.len(), cx.processor(|this, range: Range<usize>, _window, cx| {
    range.map(|ix| div().id(ix).h(px(40.)).px_3().flex().items_center().child(this.tracks[ix].title.clone())).collect::<Vec<_>>()
}))
.track_scroll(&self.scroll_handle)          // UniformListScrollHandle::new(); .scroll_to_item(ix, ScrollStrategy::Center)
.h_full();                                  // uniform_list(id, item_count, Fn(Range<usize>, &mut Window, &mut App) -> Vec<R>); fixed item height = first item's height; requires bounded height + overflow scroll (set automatically)
// variable heights: let list_state = ListState::new(count, ListAlignment::Top, px(500.)); list(list_state.clone(), |ix, window, cx| ...)
```
gpui-component also exports `v_virtual_list(view: Entity<V>, id, item_sizes: Rc<Vec<Size<Pixels>>>, |&mut V, Range<usize>, &mut Window, &mut Context<V>| -> Vec<R>)` / `h_virtual_list` / `VirtualList` (`gpui-base/src/virtual_list.rs:156`, re-exported at `gpui_kit::component::*`).
Scroll: any `.id(..).overflow_y_scroll()` div scrolls natively; with a scrollbar use `gpui_kit::component::scroll::ScrollableElement` (`use gpui_kit::component::scroll::ScrollableElement as _;`): `.id("sc").overflow_y_scrollbar()` or `.id("sc").vertical_scrollbar(&scroll_handle)` / `.scrollbar(&handle, ScrollbarAxis::Vertical)` where `scroll_handle: ScrollHandle` (gpui `div().id(..).overflow_y_scroll().track_scroll(&handle)`). `ScrollHandle` methods: `.offset()`, `.set_offset(..)`, `.scroll_to_item(..)`; `window.scroll_to_item`? not in gpui; use list handles.
Resizable: `h_resizable("split").child(resizable_panel().size(px(240.)).size_range(px(160.)..px(400.))).child(resizable_panel())` / `v_resizable("v")`; `.with_state(&Entity<ResizableState>)`, `.on_resize(|state, window, cx| ...)`; `ResizablePanel::new()` via `resizable_panel()`; `.fixed()`; `ResizablePanelGroup::new(id).axis(Axis::Horizontal)`.
Sidebar: `Sidebar::new("nav").side(Side::Left).collapsible(true).collapsed(self.collapsed).header(..).footer(..).child(SidebarMenuItem::new("Library").icon(IconName::Library).active(self.page == 0).on_click(cx.listener(..)))` (`component::sidebar::{Sidebar, SidebarMenuItem, SidebarMenu, SidebarGroup, SidebarHeader, SidebarFooter}`). `SidebarItem` items require `Clone`; `SidebarMenuItem::new(label)`.
TitleBar: `TitleBar::new().child(div().child("Mixtapes"))`; build options with `WindowOptions { ..TitleBar::window_options() }` (sets transparent titlebar, macOS traffic-light position `point(px(9.), px(9.))`, `app_owns_titlebar_drag: true`); `TitleBar::title_bar_options()`. `.window_controls(false)` hides min/max/close on Windows/Linux; `.on_close_window(cx.listener(..))` (Linux only).
Misc: `Progress::new("pos").value(0.4)` (0..1) `.loading(bool)` `.color(..)`; `ProgressCircle::new("vol").value(0.7)`; `Spinner::new().small()`; `Skeleton::new().w(px(120.)).h(px(12.))`; `Badge::new().count(3).max(9)` / `.dot()` / `.icon(IconName::Bell)` / `.color(..)`; `Tag::primary().child("FLAC")` (also `::secondary() ::danger() ::success() ::warning() ::info() ::custom(color, fg, border) ::outline()`); `Avatar::new().name("Muse").src(url_or_image_source)`; `Label` per 4.1; `Clipboard::new("id").value("text").tooltip("Copy")`; `Kbd::new("⌘K")`; `Separator` (`component::separator`); `Switch/Checkbox` per 4.3.

Table (heavier; adapt from gpui-kit examples/data_table_workflows.rs):
```rust
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableEvent, TableState};
struct TracksDelegate { rows: Vec<Track> }
impl TableDelegate for TracksDelegate {
    fn columns_count(&self, _: &App) -> usize { 3 }
    fn rows_count(&self, _: &App) -> usize { self.rows.len() }
    fn column(&self, col: usize, _: &App) -> Column {
        match col { 0 => Column::new("title", "Title").width(px(260.)), 1 => Column::new("artist", "Artist").width(px(180.)), _ => Column::new("dur", "Duration").width(px(80.)).text_right() }
    }
    fn render_td(&mut self, row: usize, col: usize, _window: &mut Window, _cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        div().child(self.text(row, col))          // or any element; `.into_any_element()` when mixing types
    }
    // optional: render_tr, render_th, render_header, perform_sort, cell_label, context_menu, render_empty
}
// view fields: table: Entity<TableState<TracksDelegate>>
let table = cx.new(|cx| TableState::new(TracksDelegate { rows }, window, cx).cell_selectable(true).sortable(true).col_resizable(true).stripe(true));
// subscribe: cx.subscribe_in(&table, window, |this, table, ev: &TableEvent, window, cx| { if let TableEvent::DoubleClickedCell(r, c) = *ev { ... } });
div().flex_1().min_h_0().child(DataTable::new(&self.table).stripe(true))   // DataTable needs bounded height
```
`TableEvent::{SelectRow(usize), DoubleClickedRow(usize), SelectColumn(usize), SelectCell(usize, usize), DoubleClickedCell(usize, usize), ColumnWidthsChanged(Vec<Pixels>), ...}` (table/state.rs:115). `TableState::delegate()/delegate_mut()`, `refresh(cx)`, `selection() -> TableSelection` (`Row(usize)` / `Cell(usize, usize)` / ...), `set_selected_row`, `set_selected_cell`, `clear_selection`, `scroll_to_row`, `selected_rows(cx)`, `rows` filter. `Column::new(key, name)` builders: `.width(px(..))`, `.sortable()`, `.ascending()/.descending()`, `.text_right()/.text_center()`, `.fixed_left()/.fixed_right()`, `.resizable(bool)`, `.movable(bool)`, `.selectable(bool)`, `.min_width(..)`, `.max_width(..)`. Table actions get key context `"DataTable"` inside a view context, e.g. `KeyBinding::new("f2", Edit, Some("OrderTable > DataTable"))`.

## 5. Images and SVG icons

```rust
use gpui_kit::{img, Image, ImageFormat, StyledImage as _, ObjectFit};
// 1) Asset path (non-URI string => AssetSource::load(path)); decoded asynchronously, cached by path:
img("covers/album.png").size(px(48.)).rounded_md().object_fit(ObjectFit::Cover)
// 2) File path / URL:
img(std::path::PathBuf::from("/music/cover.jpg"))      // ImageSource::Resource(Path)
img("https://example.com/cover.png")                  // ImageSource::Resource(Uri) via app HttpClient
// 3) Raw bytes, decoded asynchronously through GPUI's asset system (Image: Asset<Output = Arc<RenderImage>>):
let cover = Arc::new(Image::from_bytes(ImageFormat::Png, png_bytes));   // ImageFormat::{Png,Jpeg,Webp,Gif,Svg,Bmp,Tiff,Ico,Pnm} — gpui's own enum, NOT image::ImageFormat
img(cover.clone()).size(px(200.)).object_fit(ObjectFit::Cover)
// 4) Pre-decoded frame (synchronous, needs the `image` crate 0.25 for image::Frame):
//    let frame = image::Frame::new(rgba_bgra::RgbaImage); img(Arc::new(RenderImage::new(frame)))
```
* `img(source: impl Into<ImageSource>) -> Img` (elements/img.rs:212). `ImageSource` variants: `Resource(Resource)`, `Render(Arc<RenderImage>)`, `Image(Arc<Image>)`, `Custom(Arc<dyn Fn(&mut Window, &mut App) -> Option<Result<Arc<RenderImage>, ImageCacheError>>>)`. Conversions: `From<SharedUri>`, `&str` (URI => Uri else Embedded), `String`, `SharedString`, `&Path`, `Arc<Path>`, `PathBuf`, `Arc<RenderImage>`, `Arc<Image>`, closures.
* `img(...)` is an `Img` element: `.size(px(..))/.w(..)/.h(..)`, `.rounded_md()`, `.object_fit(ObjectFit::{Cover, Contain, Fill, ScaleDown, None})` (`StyledImage`), `.grayscale(bool)`, `.with_loading(|| any_element)` (placeholder while decoding, `LOADING_DELAY = 200ms`), `.with_fallback(|| any_element)` (on error), `.image_cache(&entity)` (scope cache; default global `App` image cache, keyed by source/path; use `RetainAllImageCache` for full control). `examples/image/image.rs`.
* `Arc<Image>` needs **no special handling**: `img(Arc<Image>)` calls `use_asset` internally and shows loading/fallback until decoded; for a manual placeholder: `image.use_render_image(window, cx) -> Option<Arc<RenderImage>>` (only when already cached, non-blocking) or `get_render_image` (blocks/waits). Decoding an `Image` is cached by content hash (`Image::from_bytes` hashes bytes). Asset-path bitmaps decode the same way (`Resource::Embedded` -> `AssetSource::load` -> image crate guess / SVG renderer).
* SVG icons from static bytes without filesystem: `gpui_kit::Icon::empty().data(include_bytes!("../assets/icons/play.svg"))` (gpui-component/src/icon.rs:198, copies bytes into `Arc<[u8]>`; bypasses asset path, icon resolver, and missing-icon warning) or raw gpui `svg().data(bytes).size(px(16.)).text_color(hsla)` (`svg().path(p)` uses the asset source; `svg().external_path(p)` reads a filesystem path). `Icon::rotate(radians)` / `.transform(Transformation::rotate(..))`; `Icon::path("icons/x.svg")` for an asset-path icon.
* Window/taskbar icon: `WindowOptions.icon: Some(Arc<image::RgbaImage>)` (X11 only; needs `image` dep).

## 6. Drag & drop, mouse, scrolling

```rust
#[derive(Clone)] struct TrackDrag { title: SharedString }
div().id(("track", ix)).cursor_move()
    .on_drag(TrackDrag { title: t.title.clone() }, |drag: &TrackDrag, position, _, cx| {
        // returns Entity<W> (W: Render) rendered under the cursor; position is window coords
        cx.new(|_| DragPreview { title: drag.title.clone(), position })
    })
    .drag_over::<TrackDrag>(|style, drag, _, _| style.border_1().border_color(gpui::blue()))
div().id("playlist-drop").on_drop(cx.listener(|this, drag: &TrackDrag, _, cx| { this.queue.push(drag.title.clone()); cx.notify(); }))
    .can_drop(|dragged: &dyn Any, _, _| dragged.is::<TrackDrag>())
```
(see `gpui-0.3.0/examples/drag_drop.rs`). `on_drag(value, |&T, Point<Pixels>, &mut Window, &mut App| -> Entity<W>)`, `on_drop(|&T, &mut Window, &mut App)`, `on_drag_move::<T>(|&DragMoveEvent<T>, ..|)`, `drag_over::<T>(|StyleRefinement, &T, ..| -> StyleRefinement)`, `group_drag_over::<T>("group", |s| ...)`, `can_drop`. Also `ExternalPaths` for OS file drops (`on_drop(|paths: &ExternalPaths, ..| paths.paths())`).

Mouse/keys on elements (only need `.id(..)` for hover/click/scroll):
```rust
div().id("scrub").cursor_pointer()
    .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, _, cx| { this.drag = true; cx.stop_propagation(); }))
    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| { /* ev.position: Point<Pixels> (window coords, px) */ }))
    .on_mouse_up(MouseButton::Left, cx.listener(|this, ev: &MouseUpEvent, _, cx| { this.drag = false; }))
    .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| { this.drag = false; }))
    .on_mouse_down_out(cx.listener(|this, _, _, cx| { this.close_popup(); }))
    .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| { /* ev.down.click_count; ev.modifiers */ }))
    .on_scroll_wheel(cx.listener(|this, ev: &ScrollWheelEvent, _, cx| { /* ev.delta */ }))
    .on_hover(cx.listener(|this, hovered: &bool, _, cx| { this.hovered = *hovered; cx.notify(); }))
```
`MouseMoveEvent { position, pressed_button, modifiers }`; `MouseDownEvent { button, position, modifiers, click_count, first_mouse }`; `MouseUpEvent { button, position, modifiers, click_count }`; `DragMoveEvent<T> { event: MouseMoveEvent, bounds, dragged: &T }`.

## 7. Gotchas

* **`Context` borrow rules**: don't hold `entity.read(cx)`/`cx.theme()`-derived borrows across `entity.update(...)`. `entity.update(cx, ..)` panics if that entity is already borrowed (including re-entrantly inside its own `render`/`update`). Clone `Entity`/`SharedString`/colors out of `read()` first. `cx.listener` exists precisely to avoid borrowing `cx` in closures.
* **`cx.notify()`** only tells GPUI the entity changed; call it in every state mutation that affects render. `cx.notify()` in a `&mut App` context doesn't exist — use `entity.update(cx, |e, cx| { ..; cx.notify(); })`. `window.refresh()` forces repaint; `cx.refresh_windows()` all windows.
* **`.child` vs `.children`**: `child(impl IntoElement)` one item; `children(impl IntoIterator<Item = impl IntoElement>)` — must be a single concrete `Item` type per call (use `.into_any_element()` or `.map(|x| x.into_any_element())` to mix types). `div().child("a").child(42)` (strings, numbers, `format!`, `SharedString` all implement `IntoElement`).
* **Returning different element types from `render`**: branch inside one tree, or `match` arms ending in `.into_any_element()`; `impl IntoElement` return can't be two concrete types. `Option<impl IntoElement>` is NOT `IntoElement` — use `.when_some(opt, |el, v| el.child(v))` or `if let Some(x) = .. { el.child(x) } else { el }`.
* **`.when/.map/.when_some/.when_else`** come from `FluentBuilder` (in `gpui_kit::prelude`); import `use gpui_kit::prelude::FluentBuilder as _;` if not glob-importing the prelude. Used in `render`: `.when(cond, |this| this.child(x))`, `.when_some(self.track.as_ref(), |this, t| this.child(t.title()))`. Also `Option<impl IntoElement>`: iterate `.children(iter)`.
* **Sentinel `ElementId`s**: `.id(..)` is required for any element with hover/active/click/scroll/track_focus/drag state and for `uniform_list`. Use stable unique ids (`("track", ix)`, `"play-btn"`), never index-only for reorderable lists. `ElementId` from `&str`, `SharedString`, `usize`, `(K, V)`, `ElementId::NamedChild`; duplicate sibling ids break state. `with_animation(id, ..)`, `Popover::new(id)`, `Button::new(id)`, `Checkbox::new(id)` all key state by that id — keep it stable across renders. A bare `.on_click` without `.id` won't fire (need `.id` + `StatefulInteractiveElement`); `TrackFocus` requires `.id` or `.track_focus`.
* **`defer`/`anchored`/overlays**: `window.defer(cx, |window, cx| ...)` runs after current effect cycle (use to open windows/dialogs from inside callbacks); `cx.defer(|cx| ...)` on App; `cx.defer_in(window, |this, window, cx| ...)` on entity. `deferred(child).with_priority(1)` (gpui `deferred`) paints on top of ancestors while keeping layout; `anchored().anchor(Anchor::TopLeft).position(point(px, px)).snap_to_window().child(..)` positions floating UI in window coords (or `.position(anchor_point, trigger_bounds, offset)`); components (`Popover`, menus, tooltips) already use these — prefer them over hand-rolled overlays.
* **`theme()` needs `ActiveTheme` trait in scope** (`use gpui_kit::component::ActiveTheme as _;`); `Button::primary()` needs `ButtonVariants`; `.small()` needs `Sizable`; `.disabled()` needs `Disableable`; `.selected()` needs `Selectable`. Missing trait import errors look like "no method named `primary`".
* **Components' state is entity-based**: `Input`, `Textarea`, `Editor`, `Select`, `Combobox`, `Slider`, `List`, `Table`, `ResizableGroup(with_state)` all take `&Entity<...State>`; keep the state entity in your view struct (created once in `new(window, cx)`) — recreating it in `render` resets edits. Subscribe to their events in `new(...)` and store `Subscription`s.
* **`open_dialog`/`open_sheet` builders re-run** on layer rebuild: never create entities inside; capture existing `Entity` handles. Dialogs content children don't get `Context<Self>`; use pre-created entity handles and `cx` from closures.
* **`render` can't mutate `self`** beyond fields through `&mut self`; don't call `cx.new` inside `render` (new entity each frame = leaks/reset state) — create in `new`.
* **Theme switching at runtime**: `Theme::change(ThemeMode::Dark, None, cx)` or `Theme::update(cx, |t| ...)`; both sync Base tokens and call `cx.refresh_windows()`. `cx.observe_global::<Theme>(|cx| ...)` works for reacting. Global state: `cx.set_global(MyGlobal)` / `cx.global::<MyGlobal>()` / `cx.update_global::<MyGlobal, _>(|g, cx| ...)` / `cx.observe_global::<G>(|cx| ...)` (gpui `Global` trait; apps can also use `gpui_kit::component::GlobalState` for shared component state).
* **Text selection / IME**: `Input`/`Textarea`/`Editor` handle IME composition, selection, clipboard, undo, and (with `gpui_kit::init`) native context menus automatically. For plain `Label`/text, `.selectable(true)` on `Label` (or `gpui_base` text selection on a container) enables selection. Don't intercept `on_key_down` before the focused input unless you check focus: `.on_key_down` bubbles from the focused element; call `cx.stop_propagation()` carefully — let `Input` handle typing (avoid global bindings for printable keys, use context strings like `Some("Player")` on non-input roots).
* **App fonts on Linux**: default `.SystemUIFont` may resolve to a fallback; set `Theme::update(cx, |t| t.font_family = "Inter".into())` / `.font_family("...")` on elements. Load custom fonts before first window: `cx.text_system().add_fonts(vec![...])` (returns `Result`), or install system-wide.
* **`gpui_kit::open_window` vs `cx.open_window`**: the former returns `(AnyWindowHandle, Entity<V>)` and wraps Root; use it for every window that uses dialogs/sheets/notifications/menus. Its future must be kept/alive to complete (`.detach_and_log_err(cx)`).
* **Testing hooks** (if adding tests later): `#[gpui_kit::test]` with `TestAppContext`, `gpui_kit::test::TestWindowExt` (`window.click`, `window.input`, `window.find`, `window.render_frame(cx)`), enable `gpui-kit` feature `test-support` in `[dev-dependencies]`.
