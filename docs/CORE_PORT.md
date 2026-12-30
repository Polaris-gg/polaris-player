# Core port: GTK4/libadwaita → GPUI 0.3 (gpui-kit)

Scope: remove `gtk4`, `libadwaita`, `gio`, `webkit6` and GTK-only `glib` usage from
everything except `src/audio/mod.rs` and GStreamer bindings; give `Player`,
`main`/`App` wiring, services, login, covers and the pure backend modules a
GPUI-native API on `gpui-kit 1.2` (`gpui 0.3`).

Line numbers are from the `gpui` branch at `a50a75d` unless noted. At the time of
writing, the checked-out `ci-warm` worktree already has the GPUI stub in
`src/main.rs` / `Cargo.toml` and has begun converting `src/state/mod.rs` to a
plain `PlayerState` with a `PlayerEvent` channel; the design below matches and
extends that direction. Keep the `gpui` baseline line numbers when applying
patches to the working tree where files have not changed yet.

---

## 1. Execution model used by this design

GPUI 0.3 rules that the port relies on:

- `gpui_kit::application().with_assets(Assets).run(|cx: &mut App| { gpui_kit::init(cx); ... })`
  owns the event loop. `App::to_async(&self) -> AsyncApp` is available inside
  `run`, as are `cx.foreground_executor()` and `cx.background_executor()`.
- A foreground task is created with `App/Context/AsyncApp::spawn`; it is polled on
  the main thread. `Task<T>` is from `gpui_scheduler`; dropping it cancels the
  task, `.detach()` runs it fire-and-forget, and `.await` polls it (also a
  tokio `JoinHandle` can be awaited inside a foreground task, as the GTK code
  awaited it on the GLib loop).
- Timers: `cx.background_executor().timer(dur)` returns `Task<()>`; await it in
  a foreground task. It uses the scheduler clock (so tests can fake time). There
  is no `glib::timeout_future`; use `.timer(d).await`.
- Deferred/idle work: `App::defer(f)` runs at the end of the current effect
  cycle; `ForegroundExecutor::spawn` schedules on the next main-thread turn.
  Inside an entity without a window there is no `Context::defer`; use a
  zero-duration timer in a spawned task.
- Entity change notification: `cx.notify()` on `Entity<T>`'s context; observers
  (`cx.observe(&entity, ...)`) and event subscribers
  (`cx.subscribe(&entity, ...)` for `EventEmitter<E>`) hold `Subscription`s that
  clean up on drop. `Context::emit(ev)` queues delivery as a pending effect (it
  does not re-enter the current update synchronously).
- `WeakEntity<T>::update(&mut AsyncApp, ...)` returns `Result`; a dead entity is
  ignored cleanly. `App::subscribe`/`Context::subscribe` deliver events on the
  main thread.

### Small `src/tasks.rs` abstraction (recommended)

Core modules (`Player`, `Online`, `Mpris`, `ducking`, Windows tray glue) are
currently `Rc` graphs that only need the main-thread scheduler, not an `App`
borrow. Give them one cloneable handle instead of passing `App` everywhere:

```rust
#[derive(Clone)]
pub struct Tasks {
    foreground: gpui::ForegroundExecutor,
    background: gpui::BackgroundExecutor,
}

impl Tasks {
    pub fn new(cx: &gpui::App) -> Self {
        Self {
            foreground: cx.foreground_executor().clone(),
            background: cx.background_executor().clone(),
        }
    }

    /// Poll `future` on the main thread. Fire-and-forget.
    pub fn spawn<F>(&self, future: F)
    where F: std::future::Future<Output = ()> + 'static,
    { self.foreground.spawn(future).detach(); }

    /// Return the main-thread task instead, when cancellation by drop is wanted.
    pub fn spawn_task<F>(&self, future: F) -> gpui::Task<()>
    where F: std::future::Future<Output = ()> + 'static,
    { self.foreground.spawn(future) }

    pub fn timer(&self, delay: std::time::Duration) -> gpui::Task<()> {
        self.background.timer(delay)
    }

    /// Replacement for `glib::timeout_add_local_once` / `idle_add_local_once`.
    pub fn after<F>(&self, delay: std::time::Duration, f: F)
    where F: FnOnce() + 'static,
    {
        let timer = self.background.timer(delay);
        self.foreground.spawn(async move { timer.await; f(); }).detach();
    }

    /// Await a tokio JoinHandle and run `done` on the main thread.
    pub fn on_join<T, F>(&self, handle: tokio::task::JoinHandle<T>, done: F)
    where T: 'static, F: FnOnce(Result<T, tokio::task::JoinError>) + 'static,
    {
        self.foreground.spawn(async move { done(handle.await); }).detach();
    }
}
```

`Tasks` is constructed once inside `application().run` and stored in `App`,
`Player`, `Online`, `Mpris`, etc. UI tasks that touch windows use
`cx.spawn(|weak_entity, cx| ...)` directly; `on_join` is for non-window objects.

---

## 2. Player + PlayerState architecture

### Decision: (b) `Rc<Player>` + event channel/subscription (not `Entity<Player>`)

**Recommendation: keep `Player` a plain `Rc` graph with interior mutability and
a fine-grained `PlayerEvent` channel; add a thin GPUI `Entity<PlayerHub>` that
pumps events to GPUI observers/subscribers.**

Rationale:

1. `Player` has ~35 public `&self` methods used from UI, MPRIS, media controls,
   tray, presence and scrobbler. `Entity<Player>` would turn them into
   `&mut self, cx: &mut Context<Self>` and force every call site through
   `player.update(cx, ...)`, including backend adapters that are not entities.
2. The core is deliberately testable without a window (state tests, queue
   tests). Keeping GPUI out of `Player`/`PlayerState` lets `cargo test` exercise
   the controller without constructing an `App`.
3. Reentrancy: `emit_play` currently invokes listeners synchronously while a
   player mutation is in progress (`rate`, `apply_audio_version`, etc.).
   Synchronous GPUI `Entity` updates from inside `cx.emit` subscribers risk
   nested-update panics. An async-channel pump delivers events on a later main
   loop turn and can batch/coalesce them.
4. `Entity<Player>` does buy native `cx.observe`/`cx.subscribe`; `PlayerHub`
   provides exactly that surface (`EventEmitter<PlayerEvent>` + `cx.notify()`)
   at one small boundary, without coupling the core.
5. Fine-grained events avoid repainting everything at 10 Hz: `PlayerState`
   setters publish `Position` events separately from coarse `Track`/`Status`/
   `Queue` events; the hub only calls `cx.notify()` for coarse changes and emits
   `Position`/`Seeked` for views that subscribe specifically.

If a later refactor wants `Entity<Player>` for a pure-GPUI-only tree, the
boundary is still `PlayerEvent`; only the hub and `Tasks` change.

### State and channel layout

`PlayerState` is a plain struct with `Cell`/`RefCell` fields (as being done in
the current worktree) and owns an `async_channel::Sender<PlayerEvent>`; every
setter checks for an actual change and sends one event. No GObject, no
properties, no ListStore, no signals.

```rust
#[derive(Clone, Debug, PartialEq)]
pub enum PlayerEvent {
    Status,
    Position,                                  // position and/or duration changed
    Track,                                     // title/artist/thumb/video id/like/live/source id
    Volume,
    Modes,                                     // shuffle/repeat
    Queue,                                     // entries, current index, queue summary/source
    Auth,                                      // authenticated + account fields
    QueueStarted,
    Notice(String),
    Seeked(f64),
    TrackError { video_id: String, title: String, message: String },
    Play(PlayEvent),                           // optional: fold PlayEvent into the same stream
}
```

Keep `PlayerState` constructor `pub fn new(events: async_channel::Sender<PlayerEvent>) -> Self`
(current worktree). `Player::new` should take the sender or return the receiver:

```rust
// chosen convenience: Player creates the channel and hands the receiver to the hub
pub fn new(
    net: NetHandle, downloads: Arc<Downloads>, local: Arc<LocalLibrary>,
    audio: AudioHandle, events: AudioEvents, paths: &Paths,
    tasks: Tasks,
) -> (Rc<Self>, async_channel::Receiver<PlayerEvent>)
```

If the parent prefers main to own the channel, pass
`state_tx: async_channel::Sender<PlayerEvent>` into `Player::new` instead; both
work because `PlayerState::new(events)` already takes the sender.

`PlayerHub` (new `src/ui_gpui/player_hub.rs` or `src/shell/player_hub.rs`):

```rust
pub struct PlayerHub {
    pub player: Rc<Player>,
    revision: u64,
    _pump: gpui::Task<()>,
}

impl gpui::EventEmitter<PlayerEvent> for PlayerHub {}

impl PlayerHub {
    pub fn new(
        player: Rc<Player>,
        rx: async_channel::Receiver<PlayerEvent>,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        let pump = cx.spawn(async move |this, cx| {
            while let Ok(first) = rx.recv().await {
                let mut batch = vec![first];
                while let Ok(ev) = rx.try_recv() { batch.push(ev); }
                let _ = this.update(cx, |hub, cx| {
                    let mut coarse = false;
                    for ev in batch {
                        coarse |= ev.is_coarse(); // true for everything except Position/Seeked/Play
                        hub.revision += 1;
                        cx.emit(ev);
                    }
                    if coarse { cx.notify(); }
                });
            }
        });
        Self { player, revision: 0, _pump: pump }
    }
}
```

UI observation patterns:

- A view that renders player metadata/queue controls does
  `cx.observe(&hub, |this, hub, cx| { this.apply_snapshot(&hub.read(cx).player); cx.notify(); })`
  and reads `hub.read(cx).player.state()`.
- A progress bar/lyrics view/visualizer does
  `cx.subscribe(&hub, |this, event, cx| match event { PlayerEvent::Position | PlayerEvent::Seeked(_) => cx.notify(), _ => {} })`;
  `pull_visualizer_bands()` continues to be polled from the canvas/animation
  callback, no event needed for 30 Hz spectrum frames.
- MPRIS/presence/Windows tray attach via `cx.subscribe(&hub, ...)` during app
  startup (closure captures `Rc<Mpris>` etc.) or become small `Entity`s
  themselves; they do not listen to `gtk` notify anymore.

### `PlayerState` field map (original `src/state/mod.rs:28-83` → plain struct)

| Original property (line) | Plain field type | Event on change | Notes |
|---|---|---|---|
| `status` (30) | `Cell<PlaybackStatus>` | `Status` | loading/paused/playing/stopped |
| `position` (32) | `Cell<f64>` | `Position` | 10 Hz telemetry; do not cause coarse hub notify |
| `duration` (34) | `Cell<f64>` | `Position` | |
| `title` (37) | `RefCell<String>` | `Track` | |
| `artist` (39) | `RefCell<String>` | `Track` | |
| `thumbnail_url` (41) | `RefCell<String>` | `Track` | |
| `video_id` (43) | `RefCell<String>` | `Track` | |
| `source_video_id` (47) | `RefCell<String>` | `Track` | audio-version swap source id |
| `like_status` (49) | `RefCell<String>` | `Track` | plain string is fine |
| `live` (53) | `Cell<bool>` | `Track` | |
| `volume` (56) | `Cell<f64>` | `Volume` | clamp 0..1 |
| `muted` (58) | `Cell<bool>` | `Volume` | |
| `shuffle` (60) | `Cell<bool>` | `Modes` | |
| `repeat` (62) | `Cell<RepeatMode>` | `Modes` | |
| `current_index` (66) | `Cell<i32>` | `Queue` | -1 when none |
| `queue_length` (68) | `Cell<u32>` | `Queue` | |
| `queue_duration` (70) | `Cell<u32>` | `Queue` | summed known durations |
| `queue_source_title` (72) | `RefCell<String>` | `Queue` | |
| `authenticated` (75) | `Cell<bool>` | `Auth` | |
| `account_name` (77) | `RefCell<String>` | `Auth` | |
| `account_handle` (79) | `RefCell<String>` | `Auth` | |
| `account_photo_url` (81) | `RefCell<String>` | `Auth` | |
| `queue: OnceCell<gio::ListStore>` (83) | `entries: RefCell<Vec<QueueEntry>>` | `Queue` | plain queue rows; see below |

Keep the existing accessor/emitter method names (`status()`, `set_status()`,
`is_playing_id()`, `emit_track_error()`, `emit_queue_changed()`,
`emit_queue_started()`, `emit_notice()`, `emit_seeked()`) so `player.rs` calls
stay stable; `emit_*` now send channel events (`emit_queue_changed` → `Queue`,
`emit_seeked` → `Seeked(f64)`). Note `PlayerState` currently has no `Clone` for
UI reads; `Rc`/hub snapshots or a `PlayerSnapshot` struct can be used if a view
wants a copy.

### Queue model and playlist stores (no GObject)

- `src/state/queue_entry.rs:1-96`: replace the GObject subclass with

```rust
#[derive(Clone, Debug, PartialEq)]
pub struct QueueEntry {
    pub index: u32,
    pub title: String,
    pub artist: String,
    pub video_id: String,
    pub thumbnail_url: String,
    pub playing: bool,
    pub paused: bool,
    pub track: Track,
}
impl QueueEntry {
    pub fn new(index: u32, track: Track, playing: bool, paused: bool) -> Self;
    pub fn update(&mut self, index: u32, track: &Track, playing: bool, paused: bool) -> bool; // true if any field changed
}
```

Keep `shared_ends` (`queue_entry.rs:98`) and its tests verbatim. In
`Player::sync_queue_model` (`src/player.rs:1551-1586`) there is no
`gio::ListStore::splice`: build the new `Vec<QueueEntry>` using `shared_ends`
to reuse unchanged prefix/suffix values and preserve row identity where useful
for GPUI list keys; store it in `PlayerState` via a bulk-set method or in the
hub's cached snapshot, then emit `Queue` once. `mark_current` (1511) and
`sync_paused_flag` (1533) mutate entries in place and emit `Queue` only if
something changed. GPUI list pages render from the `Vec` slice (or per-row
`Entity`s keyed by `(index, video_id)`), no `bind_property`/`connect_notify`.

- `src/state/media_object.rs`: delete the `MediaObject` GObject; keep
  `same_row` (`media_object.rs:75-83`, including signed-thumbnail comparison)
  and turn `sync_store` into a pure helper over `Vec<MediaItem>`:
  `pub fn sync_items(current: &mut Vec<MediaItem>, items: Vec<MediaItem>) -> bool`
  using the same head/tail splice logic (`media_object.rs:53-72`). Tests at
  `:98-175` convert from `gio::ListStore` assertions to `Vec` assertions.
- `src/state/track_object.rs`: unused outside playlist model; remove it (use
  `Track`/a plain `TrackRow` enum in the new page).

### `Player` struct and per-function edits (`src/player.rs`)

Struct (`player.rs:112-175`):

- Keep `me: Weak<Player>` (Rc cycle-breaking helper) and `state: PlayerState`;
  add `tasks: Tasks`.
- `session_save: RefCell<Option<glib::SourceId>>` (line 172) →
  `session_save_gen: Cell<u64>` (or `RefCell<Option<Task<()>>>`; generation is
  simpler because save is cheap and only one debounce is needed).
- `play_listeners` (162) may stay for synchronous `PlayEvent` consumers, or
  move `PlayEvent` into the same `PlayerEvent` channel; scrobbler/presence
  then subscribe to `PlayerHub` instead of `on_play`.
- All other `Rc`/`RefCell`/`Cell` fields stay as-is: they are already
  single-threaded and need no GPUI context.

Imports: delete `use gio::prelude::*;` (12) and `use gtk::glib;` (24); remove
`glib::filename_to_uri` at 912 in favor of a new path helper.

New: `pub fn new(..., tasks: Tasks) -> (Rc<Self>, async_channel::Receiver<PlayerEvent>)`
(`player.rs:178-214`) — same body, `Rc::new_cyclic`, initialize
`session_save_gen: Cell::new(0)` and `tasks`. If the parent keeps `PlayerState`
constructed elsewhere, pass the sender; no other call-site changes outside
`main.rs` tests.

Replacement patterns (exact sites):

| Location (function, lines) | Current GLib construct | Replacement |
|---|---|---|
| `backfill_album` 262-278 | `glib::spawn_future_local` (271) awaiting `net.spawn` handle, weak upgrade | capture `let weak = self.weak_self(); let tasks = self.tasks.clone();` then `tasks.spawn(async move { let album = handle.await...; if let Some(player)=weak.upgrade() { player.refresh_track_metadata(...) } });` (inside player methods `self.tasks.on_join(handle, move |res| ...)` also works) |
| `schedule_session_save` 346-358 | `glib::timeout_add_local_once(1500ms)` (351) + `session_save` SourceId | `let gen = self.session_save_gen.get()+1; self.session_save_gen.set(gen); let weak=self.weak_self(); let tasks=self.tasks.clone(); tasks.after(Duration::from_millis(1500), move || { if let Some(p)=weak.upgrade() { if p.session_save_gen.get()==gen { p.save_session(); } } });` |
| `save_session` 360-378 | `session_save.take().remove()` (364-366) | drop those lines; debounce is generation-checked |
| `rate` 460-501 | `glib::spawn_future_local` (493), `emit_notice` (498) | `tasks.spawn` or `on_join(handle, ...)`; weak upgrade then `apply_like_locally` + `state.emit_notice` (channel event) |
| `start` 551-589 | three `glib::spawn_future_local` (558 control, 567 telemetry, 576 auth watch) | three `self.tasks.spawn(async move { ... })`; inside each, `let Some(player)=weak.upgrade() else { break/return };` as today. Control/telemetry loops call `on_audio_event`/`on_telemetry` on main thread; auth loop awaits `auth.changed()` as today. `validate_session` 592-602 already uses only `net.spawn` (stays). |
| `spawn_resolve` 910-1050 | `glib::filename_to_uri` (912), `glib::idle_add_local_once` (932), `glib::spawn_future_local` (983) | 912: `crate::paths::file_uri(&p)`; 932: `let weak=...; self.tasks.after(Duration::ZERO, move || { if let Some(player)=weak.upgrade().filter(|p| p.current.get()==generation) { player.skip_to_downloaded(); } });`; 983: `self.tasks.spawn(async move { let outcome=handle.await; ... })` (or `on_join`); keep `inflight` AbortHandle (`handle.abort_handle()`, 979) for cancelling the tokio request; after awaiting into main, weak-upgrade and apply exactly as now. `track-error` at 1041 uses existing `state.emit_track_error`. |
| `measure_download` 1053-1067 | `glib::spawn_future_local` (1061) | `self.tasks.spawn(async move { let (Some(player), Ok(true)) = (weak.upgrade(), handle.await) else { return }; if player.current.get()==generation { player.apply_gain(&video_id) } });` |
| `play_then_radio` 1680-1715 | `glib::spawn_future_local` (1692) | `self.tasks.spawn` with same weak/upgrade; method stays `self: &Rc<Self>` |
| `play_link` 1729-1753 | `glib::spawn_future_local` (1734) | `self.tasks.spawn`; stays `self: &Rc<Self>` |
| `start_radio` 1756-1781 | `glib::spawn_future_local` (1764) | `self.tasks.spawn`; stays `self: &Rc<Self>` |
| `start_infinite_fetch` 1820-1858 | `glib::spawn_future_local` (1850) | `self.tasks.spawn` (or `on_join`); weak upgrade |
| `force_radio_extend` 1862-1918 | `glib::spawn_future_local` (1904) | `self.tasks.spawn`; weak upgrade; `apply(step)` unchanged |

Everything else in `player.rs` needs no GLib change:

- No spawn/timer/glib calls: `emit_play` (222-226), `precache_neighbours`
  (231-257, uses `net.spawn` fire-and-forget), `refresh_track_metadata`
  (282-292), `set_history_mode` (295), `set_keep_session` (302),
  `restore_session` (316), `set_download_liked` (381), getters (385-450),
  `fill_liked_stubs` (515, `net.spawn` only), `apply_like_locally` (540),
  `shutdown` (604), all queue API (616-749), transport API (771-821),
  `stream_debug` (1090-1123; keep async `&self` — callers hold `Rc<Player>`
  across await, no Entity borrow), `skip_to_downloaded` (1126),
  `offline_changed` (1145), `advance_after_failure` (1158), `arm_gapless`
  (1164), `on_audio_event` (1185-1297), `on_telemetry` (1299-1348),
  `apply_auth` (1350), `apply_track_metadata` (1372), `wants_audio_version`
  (1420), `apply_audio_version` (1437), `arm_audio_version` (1466),
  `refine_metadata` (1481), `mark_current` (1511), `sync_paused_flag` (1533),
  `sync_queue_model` (1551), `queue_source_id`/`queue_is_infinite` (1597/1601),
  `record_play` (1612, `net.spawn`), `log_local_play` (1648), `extend_queue`
  (1665), `next_stamp` (1719), `maybe_extend_infinite` (1800),
  `fetch_new_radio_tracks` (1922).
- All `state.emit_*` calls are covered by the event channel: `rate` 473/498,
  `play_tracks` 652, `play_tracks_around_current` 676, `add_to_queue` 686,
  `seek` 805, `spawn_resolve` 1041, `skip_to_downloaded` 1138,
  `on_audio_event` 1292, `sync_queue_model` 1584.
- `emit_play` sites 290, 463, 902, 1226, 1460, 1507 stay as listener calls or
  emit `PlayerEvent::Play`; if folded into the hub, remove `play_listeners`
  and route scrobbler/presence to `PlayerHub`.
- `session_save` field is the only `glib::SourceId`; no other timers exist in
  `player.rs`.
- `on_telemetry` at 1311 updates `position` every 100 ms: leave setter sending
  `Position` events; `PlayerHub` must not `notify()` coarse observers for it.

---

## 3. `main.rs` + `App` wiring / services

Baseline `src/main.rs:84-282` is a `glib::ExitCode` main with
`adw::Application` signal closures. Replace with:

```rust
fn main() {
    // process tunables before any thread, as today
    bootstrap::cap_malloc_arenas();
    bootstrap::raise_fd_limit();
    bootstrap::prefer_bundled_programs();
    bootstrap::use_bundled_runtime();
    bootstrap::use_bundled_fonts(); // keep only platform font registration that still applies
    bootstrap::set_app_user_model_id();
    bootstrap::register_link_scheme();
    let paths = Paths::discover();
    bootstrap::init_logging(&paths);
    #[cfg(target_os = "macos")] { macos::use_keychain_roots(&paths.cache_dir); macos::listen_for_links(); }
    i18n::init(&paths);
    gst::init()... // map error to eprintln/exit
    // tokio runtime, NetHandle, demo resolver, audio::spawn, net::twins/loudness init,
    // lyrics, downloads, scrobbler, local library (unchanged, lines 115-159)
    gpui_kit::application()
        .with_assets(crate::assets::MixtapesAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let tasks = Tasks::new(cx);
            let (player, state_rx) = Player::new(net.clone(), downloads.clone(), local.clone(), audio, audio_events, &paths, tasks.clone());
            let hub = cx.new(|cx| PlayerHub::new(player.clone(), state_rx, cx));
            // store AppState in a GPUI Global; wire player.start()/fill_liked_stubs()/restore_session()
            // exactly in the old on_startup order (old lines 243-259).
            // Mpris::start, tray::start, presence::wire, ducking::start receive state/hub/tasks.
            // Open root window once; demo::install after window exists.
            // cx.on_app_quit(...) or post-run cleanup for mpris/tray/scrobbler/discord/player.
        });
    // runtime.shutdown_timeout(Duration::from_secs(2)) if runtime stays outside;
    // if runtime is moved into the closure, drop it in on_app_quit.
}
```

Line-by-line call-site list of what disappears/changes:

- `main.rs:89` `bootstrap::enable_gpu_rendering()` — GTK GDK_DEBUG only; delete
  function `bootstrap.rs:214-233` and call.
- `main.rs:101` `bootstrap::apply_gsk_renderer_pref(&paths)` — GTK GSK
  renderer pref (`bootstrap.rs:247-269`) delete; remove the renderer pref rows
  in preferences later.
- `main.rs:105-108` `gio::resources_register_include!("mixtapes.gresource")`
  — delete with gresource (assets embedded via `AssetSource`, see §7).
- `main.rs:109` `glib::set_application_name` — GTK app name; GPUI window title
  handles it.
- `main.rs:175-230` `adw::Application::builder`, `connect_startup`,
  `connect_activate`, `connect_open`, `connect_shutdown` — delete. Startup work
  moves into `run` closure/`cx.on_app_quit`; activate becomes `open_window`
  returning `Task<Result<WindowHandle<Root>>>`; open-file/link handling is not
  supplied by GPUI (`GApplication::open` has no direct equivalent). Parse
  `std::env::args()` for `mixtapes://` / YouTube links at startup and pass to
  root `open_link`; for handing a link to an already-running process add a
  small single-instance IPC (e.g. Unix socket/zbus on Linux, named pipe on
  Windows) or accept a new process; GPUI `App::register_url_scheme` exists but
  does not route `open` events itself.
- `main.rs:236-241` `gdk::Display`, `gtk::IconTheme`, default icon — delete;
  window icon comes from GPUI/desktop entry; SVG asset source handles icons.
- `main.rs:242` `ui::load_css()` — delete; GSС stylesheet replaced by GPUI
  styling/theme (see appearance).
- `main.rs:243-245` cover init/track lookups — move to `cover_store` (§5/§7)
  and call inside `run` before window creation.
- `main.rs:248` `ctx.player.start()` — call after GPUI/Player created; no
  running GLib main context needed now (`Tasks` owns the executor).
- `main.rs:249-253` `fill_liked_stubs`, `restore_session` — same order.
- `main.rs:254` `Mpris::start(ctx)` — new signature taking
  `MprisDeps { player, net, paths, tasks, hub, actions }`; Linux/dbus work stays
  tokio; main-thread callbacks use `Tasks` and `PlayerHub` subscription. On
  macOS `now_playing` and Windows `smtc` keep same API shape; they also have
  their own `glib::spawn_future_local`/`connect_notify_local` to replace
  (`now_playing.rs:11,131,154,175,247`; `smtc.rs:34,109,132,151`).
- `main.rs:255` `tray::start(ctx)` — Windows-only; replace `glib::idle_add_local_once`
  (`tray.rs:147,151`) with `Tasks::after(Duration::ZERO, ...)`, `connect_notify_local`
  (`tray.rs:132`) with hub subscription, and `gio::Application::default().quit()`
  (`tray.rs:213`) with injected `UiActions::quit` (calls `cx.quit()` on root).
  Non-Windows stub stays.
- `main.rs:256` `presence::wire(ctx)` — rewrite `presence.rs:20-50` `on_play`
  can stay if kept; replace `state.connect_status_notify` / `position_notify`
  (`presence.rs:40-49`) and `connect_notify_local` loop (`presence.rs:72-87`,
  lines 76,83) with `PlayerHub` subscriptions (`Status`, `Position`, `Track`,
  `Seeked`). `update_discord(&App)` becomes a plain function taking
  `(&Player, &Discord, &Paths)`; no GLib.
- `main.rs:257-258` `ducking::start(ctx)` — `ducking.rs:39-62` uses only one
  `glib::spawn_future_local` (line 58) for the channel loop; replace with
  `tasks.spawn` (or root entity task). Tokio polling loop unchanged.
- `main.rs:259` auth log `ctx.net.client().auth_state()` unchanged.
- `main.rs:262-282` `on_activate`, `MainWindow::new`, `demo::install`,
  `timeout_add_local_once(700ms)` welcome/release notes: open root window via
  `open_window(WindowOptions::default(), cx, |_, cx| cx.new(|cx| Root::new(..., cx)))`;
  hold `WindowHandle`/root entity in state; replace timeout with
  `tasks.after(700ms, ...)` or entity spawn timer; `MainWindow::new` replaced by
  GPUI root; `welcome_or_release_notes` (`window.rs:418-426`) becomes root action.
- `App` struct (`main.rs:62-82`): `window: RefCell<Option<Rc<MainWindow>>>` →
  `Option<WindowHandle<Root>>`/`Entity<Root>`; `download_events` receiver is
  drained by a GPUI task spawned by root (`ui/context.rs:150-159` currently uses
  `glib::spawn_future_local`), not by `MainWindow::new`; `mpris` no longer needs
  `Rc<Mpris>` in a `RefCell` if owned by a GPUI global/entity; add `tasks`,
  `hub`, `online`.
- `auth check`: `ui/window.rs:669-708` currently `glib::spawn_future_local`
  around `client.subscribe_auth()` and `glib::timeout_add_local_once(500ms)`.
  Replace with a root entity `cx.spawn` task looping `auth.changed().await`
  (or `tasks.spawn` + `after(500ms, show_login)`), switching on `AuthState`
  exactly as today (`Anonymous` + `login_skipped` → stop; `Anonymous|Invalid`
  + online → show GPUI login; offline → toast; `Authenticated` → break;
  `Unverified` → wait). Keep `Player::validate_session` (`player.rs:592-602`)
  on `net.spawn`.
- `macos.rs` (`adw::Application` menu at 87-... and `gio::SimpleAction` at 232,
  `glib` at 11,25,114,308,320,371): replace app menu install (`main.rs:189-192`)
  with GPUI keybindings/actions or platform menu if available; remove `gio`/`gdk`
  trackpad hack (`macos.rs:307-325`, use CoreGraphics/objc if still needed);
  replace `glib::base64_encode` (`macos.rs:371`) with `base64` crate; remove
  `gio` dep from Cargo target section. `use_keychain_roots` itself uses macOS
  Security framework via raw FFI and only needs PEM encoding.
- `bootstrap::use_bundled_fonts` (`bootstrap.rs:172-212`): keep macOS
  CoreText registration; Windows Pango/fontconfig env (`PANGOCAIRO_BACKEND`,
  `FONTCONFIG_FILE`) and macOS `GDK_PIXBUF`/`GSETTINGS`/`GIO_MODULE` env in
  `use_bundled_runtime` are GTK-only; review GStreamer needs (keep `GST_*`,
  maybe `GIO_MODULE_DIR` only if glib/GIO modules are needed by GStreamer; drop
  `GDK_PIXBUF_MODULE_FILE`, `GSETTINGS_SCHEMA_DIR` unless gst plugins need it).
- Demo hooks (`src/demo.rs`, 1285 lines): nearly all of `install`
  (`demo.rs:136-...`) uses `glib::timeout_add_local_once`, `timeout_add_local`
  (`:262`, `:345`, `:365`), `glib::ControlFlow`, `gtk::gio::Application`
  (`:463`), `window.surface()/gdk::Toplevel` (`:1031`), GTK screenshots and
  widget-tree walks. Port `Demo` to a GPUI controller/root-entity API:
  replace `ctx_w.window.borrow()` with `WindowHandle`/root action, timers with
  `Tasks::after`/entity `cx.spawn` + `.timer()`, `present` with
  `window.activate_window()`, `select_tab`/`show_sheet_page` with root methods,
  screenshots with a GPUI screenshot/render hook, and drop GTK-only widget
  introspection options. Don't block the core port on demo parity; keep
  `from_env` and stage/autoplay first.

---

## 4. Backend file inventory (GTK/GLib/GIO/WebKit use + disposition)

Legend: **logic** = keep concept, replace runtime call; **UI** = delete with GTK
widget layer.

| File | Every GTK/GLib/GIO/WebKit reference (line) | Verdict |
|---|---|---|
| `src/player.rs` | imports 12 `gio::prelude`, 24 `gtk::glib`; `glib::SourceId` 172; `spawn_future_local` 271, 493, 558, 567, 576, 983, 1061, 1692, 1734, 1764, 1850, 1904; `timeout_add_local_once` 351; `idle_add_local_once` 932; `filename_to_uri` 912 | logic; port per §2. No GTK widgets. |
| `src/state/mod.rs` | GObject/glib at 1-13, 30-114, wrapper 116-122, signal connect 169-175; already replaced in worktree | logic; event channel + plain struct |
| `src/state/queue_entry.rs` | glib 6-7, 14-15, 36-48, 52; `gio` not used; `shared_ends` 98 pure | replace GObject with plain struct; keep `shared_ends` |
| `src/state/media_object.rs` | gio/glib 6-7, 15-31, 53, 92-175 tests | plain `Vec<MediaItem>` + `same_row`/`sync_items` |
| `src/state/track_object.rs` | glib 2-3, 7, 15-31 | remove; use `Track` |
| `src/mpris.rs` | imports 15-16; `spawn_future_local` 435, 461, 677; `idle_add_local_once` 649, 718; `gio::Application` 496; `gtk::gdk_pixbuf` 786-787 (819 function `save_square_jpeg`) | D-Bus half is pure tokio, stays; replace spawns/idles with `Tasks`, quit with callback, pixbuf with `image`; subscribe to `PlayerHub` instead of `visit watch_state` 510-571 |
| `src/net/online.rs` | `use gtk::glib` 11; `spawn_future_local` 126 | logic; add `Tasks`/foreground executor, probe stays tokio; callbacks on GPUI main thread |
| `src/paths.rs` | `glib::user_data_dir` 32, `user_cache_dir` 33, `user_special_dir(Music)` 76 | logic; use `dirs`/XDG helper preserving `$XDG_*`/Windows/macOS and `MIXTAPES_MUSIC_DIR`; add `file_uri`/`path_from_uri` |
| `src/bootstrap.rs` | `glib::user_cache_dir` 136; GTK-only functions `use_bundled_runtime` env 126-170, `use_bundled_fonts` 172-212, `enable_gpu_rendering` 214-233, `apply_gsk_renderer_pref` 247-269 | keep malloc/fd/programs/AppUserModelID/link registration/logging; replace 136 with platform cache dir; delete GSK/GDK funcs; trim GTK env; keep GStreamer env |
| `src/i18n/mod.rs` | `glib::language_names` 150 (also sets `LANGUAGE` 145-149) | logic; replace with env (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG`) / `sys-locale`; keep catalog macros/compile |
| `src/discord.rs` | `glib::uuid_string_random` 408, 432 | logic; `uuid` crate v4 or time/counter nonce; rest pure worker thread |
| `src/model.rs` | `glib::Enum` derive 147, 157 | logic; drop derive/attributes; rest pure |
| `src/downloads/mod.rs` | `glib::DateTime::now_local` format 831 | logic; `chrono::Local::now().format("%Y-%m-%dT%H:%M:%S")`; also move `ui::cover::fetch_cover_bytes` call at 460 to `cover_store` |
| `src/ui/cover.rs` | imports 12; cache 165-171; `load_texture` 179; `SquarePaintable`/glib objects 274-350 (`#[glib::object_subclass]` 287, 337, 343); `gtk::Image` 352-411; spawns 447, 483; `timeout_future` 486; `filename_from_uri` 562; `cached_texture` 597; gdk decode 609-638; `remember` 640 | **mixed**: move pure ingest/cache to `cover_store.rs` with `image` + `RenderImage` (§6); UI widget becomes GPUI `CoverView` entity |
| `src/ui/cover_effects.rs` | `glib::filename_from_uri` 163; test `glib::filename_to_uri` 563, 586 | logic, almost as-is; use path URI helpers; rest pure `image`/OkLCh |
| `src/ui/appearance.rs` | `adw::`/`gtk`/`gdk`/`glib` 16-17, 183-185, 211, 215, 230-231, 244, 270, 275, 302, 412, 437, 454, 511, 537-538, 552, 560 | **UI**: replace CSS cascade with GPUI theme/state; keep color math from `color_utils` + `cover_effects` |
| `src/ui/color_utils.rs` | none (only a comment mentioning libadwaita at 107) | pure, stays as-is |
| `src/lyrics/**` | only `src/lyrics/providers/qqmusic.rs:166` `glib::base64_encode` | almost all as-is; replace with `base64::engine::general_purpose::STANDARD.encode(&mixed)` then existing filter; no UI deps |
| `src/net/history.rs` (extra) | `glib::monotonic_time` 123 in `cpn()` | replace with `SystemTime`/counter/xorshift seed; pure otherwise |
| `src/audio/mod.rs` | `glib::MainContext` 179, `MainLoop` 165/180, `ControlFlow` 190/200/520/607/609, `ThreadGuard` 197, `timeout_source_new` 198, `EnumClass/FlagsClass/Type/ParamSpec` 258/278/303/308/406/736/817/873, `user_special_dir` 805, `filename_to_uri` 831 | **allowed exception**: GStreamer bindings pull glib; keep, optionally swap `glib::filename_to_uri` / `user_special_dir` to path helpers; audio thread's own MainContext is independent of GTK |
| `src/tray.rs`, `presence.rs`, `ducking.rs`, `now_playing.rs`, `smtc.rs`, `macos.rs` | listed in §3 | remove GTK/glib runtime/signals; services stay tokio where possible |

`src/lyrics` modules have no other GTK/GLib/GIO usage (`mod.rs`, `cache.rs`,
`chain.rs`, `lrc.rs`, `matching.rs`, `model.rs`, `own.rs`, `prefs.rs`,
`romanize.rs`, `script.rs`, `timing.rs`, `ttml.rs`, all providers other than
`qqmusic.rs` line 166). They can move unchanged out of `ui` readiness.

---

## 5. Login: GPUI-only flow (no WebKit / GTK / wry)

### What `YtMusic` already offers (`src/net/ytmusic.rs`)

| API (line) | Exact signature | Behaviour |
|---|---|---|
| `new` (121) | `pub fn new(paths: &Paths) -> anyhow::Result<Arc<Self>>` | Loads `paths.auth_file` (`headers_auth.json`) without validating; publishes `Unverified` or `Anonymous`. |
| `auth_state` (168) | `pub fn auth_state(&self) -> AuthState` | `Anonymous`, `Unverified`, `Authenticated(AccountInfo)`, `Invalid(String)`. |
| `subscribe_auth` (172) | `pub fn subscribe_auth(&self) -> tokio::sync::watch::Receiver<AuthState>` | Watch channel for auth watcher. |
| `login` (281) | `pub async fn login(&self, input: &str) -> Result<AccountInfo, NetError>` | Accepts (a) path to an existing JSON file, (b) raw JSON object string, (c) raw `Key: Value` header block with a `Cookie` header (`parse_auth_input` 487-512 rejects otherwise). Normalizes headers (450-472), fills defaults UA/Accept-Language/Content-Type, installs session (requires SAPISID), calls `account_info()`, writes normalized headers JSON to `paths.auth_file` on success, publishes `Authenticated`; on failure clears session and returns `InvalidAuth`. |
| `logout` (306) | `pub async fn logout(&self)` | Removes `paths.auth_file`, clears session/api/likes, publishes `Anonymous`. |
| `validate` (256) | `pub async fn validate(&self) -> Result<AuthState, NetError>` | Confirms with `account/account_menu`; `Authenticated` / `Invalid`; transport errors return Err and keep state. |
| `channel` (322) | `pub fn channel(&self) -> Option<String>` | Current brand-account page id. |
| `accounts` (340) | `pub async fn accounts(&self) -> Result<Vec<Account>, NetError>` | Empty without session; posts `account/accounts_list`, parses `Account { name, byline, handle, photo_url, page_id, selected }` (`parse_accounts` 405-447). Account itself has `page_id: None`; brand channels `Some`. |
| `set_channel` (328) | `pub async fn set_channel(&self, page_id: Option<String>) -> Result<AuthState, NetError>` | Updates `page_id`, reinstalls headers with `with_user`, clears likes, runs `validate()`. Caller persists pref `CHANNEL_PREF = "account_page_id"` (118). |
| `media_auth` (185) / `browser_headers` (201) | synchronous snapshots | Used by GStreamer/yt-dlp and plain HTTP after login. |
| helpers `normalize_headers` (450), `parse_accounts` (405), `account_info` (382) | public/private helpers | Reusable by UI/tests; no new login backend needed. |

`NetError` variants (`ytmusic.rs:24-42`): `Transport(reqwest)`, `Api(ytmusicapi)`,
`Http{status,message}`, `Unauthenticated`, `InvalidAuth(String)`, `Message`,
`Io`, `Json`; map these to localized dialog status text.

### GPUI login view (replaces `src/ui/login.rs`)

Delete `LoginDialog` GTK/WK/WebView and all webkit6/wry code (lines 14-17,
21-562, platform `native_parent` blocks). Keep `LOGIN_SKIPPED_PREF` and
`login_skipped`/`set_login_skipped` (564-575) moved to a GTK-free auth UI module.

Implement `LoginView` as a GPUI `Entity` rendered in a modal overlay/dialog in
the root window (GPUI 0.3 has no native modal `WindowOptions`; use a root-level
overlay or a `WindowKind::Floating`/PopUp child window if preferred; overlay
matches onboarding and avoids parent-window handle plumbing):

```rust
enum LoginMode { FilePath, Headers, Json }

pub struct LoginView {
    client: Arc<YtMusic>,          // ctx.net.client().clone()
    paths: Paths,
    mode: LoginMode,
    path_input: Entity<InputState>, // gpui-component text input; or String state
    headers_input: Entity<InputState>,
    json_input: Entity<InputState>,
    busy: bool,
    status: Option<Result<String, String>>,
    step: LoginStep,                // Form | ChannelPicker(Vec<Account>, Option<String>)
    on_success: Option<Rc<dyn Fn(&mut App)>>,
    on_close: Option<Rc<dyn Fn(&mut App)>>,
}
```

Layout / actions:

1. Header: “Sign in to YouTube Music”, Close/Skip button. Closing when
   `!client.is_authenticated()` calls `set_login_skipped(&paths, true)` (match
   old close handler `login.rs:83-92, 312-323`) and `on_close`.
2. Mode switcher (three tabs/radio): **Headers**, **JSON**, **File path**.
   - **Headers**: multiline input for raw browser request headers, default
     placeholder `cookie: __Secure-3PAPISID=...; SAPISID=...\nuser-agent: ...`.
     Helper text explains: sign in at `music.youtube.com` in the system browser
     (`App::open_url("https://music.youtube.com/")` opens it), open DevTools →
     Network, reload, select a request to `music.youtube.com/youtubei/v1/browse`
     (or any music.youtube.com request), “Copy request headers” and paste here.
     Must include the `Cookie` header with `SAPISID`/`__Secure-3PAPISID`
     (and optionally `X-Goog-AuthUser`, `X-Goog-Visitor-Id`, `User-Agent`); the
     `Authorization: SAPISIDHASH ...` header is optional (the crate mints it).
     This is what WebKit used to capture on the first authenticated browse.
   - **JSON**: multiline input for a `browser.json` / `headers_auth.json` object
     (`{"Cookie":"...","User-Agent":"...", ...}`); same instructions to export
     cookies/headers from a browser extension or copy the JSON. Flat string map
     only.
   - **File path**: text field + Browse button using
     `cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(...) })`;
     await the oneshot in an entity task, put returned `PathBuf` into field.
     Submit passes the path string; `YtMusic::login` reads the file. Also offers
     importing existing `<data>/headers_auth.json`/`browser.json`.
3. Submit (“Sign in”): trim/validate input locally (empty → status error; raw
   headers must contain a `Cookie` line, matching `parse_auth_input`; file must
   exist or can let backend error). Set `busy=true`, `status="Signing in…"`,
   disable controls. Spawn on foreground:
   `let handle = net.spawn(async move { client.login(&input).await });`
   then await handle in `cx.spawn` (or `tasks.on_join`). On
   `Ok(Ok(info))`: `set_login_skipped(&paths, false)`, call `on_success`,
   clear inputs, status green “Signed in as {name}”; then if `busy` cleared,
   query `client.accounts()`: if `accounts.len() > 1` switch to
   `LoginStep::ChannelPicker`; else close dialog (or show success + Close).
   On `Ok(Err(err))`: classify (`InvalidAuth` → “The server did not accept the
   session. Check the Cookie header and try again.”; `Transport` → network
   error; `Io`/`Json` for file parse; `Api`/`Http(status)` with status), set
   `busy=false`, status red, keep inputs for retry. On JoinError/cancel ignore.
4. Channel picker step (also reusable in onboarding/preferences): list
   `Account` rows (`name`, `byline`/`handle`, avatar via cover loader from
   `photo_url`; check mark on `account.page_id == client.channel()` or
   `account.selected` when none). Clicking a row: if same page id do nothing;
   otherwise persist `CHANNEL_PREF` (`paths.update_prefs` insert
   `account_page_id = page_id.unwrap_or_default()`), run
   `client.set_channel(page_id)` on tokio; on `Authenticated(info)`:
   `net.caches().clear_library_ids()`, clear/reload library page, toast
   “Now using {name}”, close; on error toast “Could not switch the channel”
   and remain (mirrors `preferences.rs:257-333`, `onboarding.rs:177-247`).
   Also offer “Skip”/use Google account (`page_id: None`) which calls
   `set_channel(None)`.
5. Startup auth watcher: replace `window.rs:669-708` with GPUI task on root as
   in §3. If `onboarding::pending(ctx)` skip; if `Anonymous` and
   `login_skipped` stop; if `Anonymous | Invalid` and online, show LoginView
   after a 500 ms `Tasks`/entity timer; offline toast; `Unverified` waits;
   `Authenticated` stops. `show_login` (`window.rs:566-580`) opens the GPUI
   dialog and wires `on_success` to refresh library/toast; onboarding step
   (`onboarding.rs:155-170`) calls the same dialog and advances to its channel
   step. Preferences account group (`preferences.rs:250-333`, `599+` logout)
   should call the same view; logout awaits `client.logout()` then refresh auth
   UI; remove `gtk::prelude::WidgetExt::activate_action` menu action
   (`preferences.rs:183-186`).

Security/logging: don't log raw header strings; `YtMusic::login` writes
normalized headers to `headers_auth.json` as before (consider `0600` on the
written file; optional improvement). `clear_webkit_cookies` (`login.rs:208`) is
deleted with WebKit.

---

## 6. Cover loading: GPUI `RenderImage` replacement (`src/ui/cover.rs`)

### Data types and loading split

Replace `gdk::Texture` with `Arc<gpui::RenderImage>`; deploy-cached images are
passed to GPUI as `ImageSource::Render` (impl at `gpui-0.3.0/src/elements/img.rs:118`),
which uses the element's `img()` and caches GPU textures by `RenderImage.id`.
GPUI `Image`/`ImageSource::Image` + `Image::from_bytes` + `use_render_image`
(`gpui-0.3.0/src/platform.rs:3675+`) also exists, but manual `RenderImage` is
better here because covers need authenticated/fallback fetches, disk cache,
and exact size selection.

Split `src/ui/cover.rs` into:

1. **Backend `src/cover_store.rs` (no GPUI, no GTK; moves into core):**
   - Keep everything currently in `cover.rs` except GObject/GTK: `set_track_art_lookup` (42), `is_downloaded` (51), `cached_track_art` (57), `track_art` (69), `track_cover_address` (81), `init_disk_cache` (89), `disk_path` (111), `disk_path_any_size` (118), `disk_copy` (135), `address_hash` (142), `unsigned_address` (147), `write_disk` (154), `fallback_chain` (537), `fetch_cover_bytes` (510), `retry`/cache bookkeeping, `DISK_LIMIT`, `NET_SLOTS` semaphore, `LOAD_SETTLE`, `CACHE_LIMIT`, `COMPACT_SIZE/MAX_BASE`.
   - Replace `glib::filename_from_uri` (562) with `crate::paths::path_from_uri(url)` (accepts `file://`, absolute paths; Windows drive letters).
   - Replace decode (`decode_bounded` 609, `decode_for_disk` 616-638) with `image` crate:
     ```rust
     pub struct DecodedCover { pub width: u32, pub height: u32, pub bgra: Vec<u8> }
     pub fn decode_bounded(bytes: Vec<u8>, target: Option<u32>) -> Result<DecodedCover, String>;
     pub fn decode_for_disk(bytes: Vec<u8>, target: Option<u32>) -> Result<(DecodedCover, Vec<u8>), String>;
     ```
     Use `image::load_from_memory` / `ImageReader` (JPEG/PNG/WebP features already in Cargo), for `Some(target)`: `side = target*2`, compute cover-fit scale `max(side/w, side/h)`, resize bilinear (`FilterType::Triangle`), center crop to `side`/min, keep alpha (`img.color().has_alpha()`) → PNG else JPEG quality 92 via `image::codecs::jpeg::JpegEncoder`/`png`; convert RGBA to BGRA (`swap(0,2)`) to match GPUI (`RenderImage` expects BGRA bytes, cf. `gpui-0.3.0/src/platform.rs::decode_static_image`). For `target=None`, keep full-size decoded image and source bytes.
   - `pub async fn load_decoded(net: &NetHandle, url: &str, target: Option<u32>) -> Option<DecodedCover>` contains the former `load_texture` network/disk/cache-fetch logic (179-270) and decodes on `tokio::task::spawn_blocking`; it does not touch GPUI. Keep local-file fast path, disk-first, fallback chain, `NET_SLOTS`, offline disk fallback.
   - Pure cache API for the main thread:
     ```rust
     pub fn cached_image(url: &str, target: Option<u32>) -> Option<Arc<RenderImage>>;
     pub fn remember_image(key: String, image: Arc<RenderImage>);
     pub fn forget_texture(url: &str);
     ```
     The in-memory map is `HashMap<String, Arc<RenderImage>>` keyed by `cache_key(url,target)` (`"{url}\n{target}"`), with `VecDeque` LRU and `CACHE_LIMIT = 64` exactly as `remember` (640-658). Keep it `thread_local!` (all GPUI rendering/creation happens on the main thread) or a `OnceLock<Mutex<...>>` if loading tasks create `RenderImage` on the main thread; keep `cached_texture` name returning `Option<Arc<RenderImage>>` for call-site familiarity.
   - `pub fn to_render_image(img: DecodedCover) -> Arc<RenderImage>` runs on the **main thread**: build `image::RgbaImage::from_raw(w, h, bgra)` (bytes already BGRA order), `RenderImage::new(image::Frame::new(buffer))`; `RenderImage::new` assigns a monotonic `ImageId`, so keeping the same `Arc` in the cache keeps the GPU texture identity.

2. **GPUI `CoverView` entity (`src/ui_gpui/cover_view.rs`):**
   ```rust
   pub struct CoverView {
       net: NetHandle,
       tasks: Tasks,
       base_size: Pixels,     // logical size; compact mode applies COMPACT_SIZE
       compact: bool,
       current_url: Option<String>,
       track_id: String,
       image: Option<Arc<RenderImage>>,
       load_seq: u64,
       failed: bool,
   }
   ```
   - `impl Render for CoverView`: if `image` is `Some`, render
     `img(Arc::clone(img)).object_fit(ObjectFit::Cover).size(px).rounded(...)`; GPUI's
     `object_fit(ObjectFit::Cover)` (`gpui-0.3.0/src/style.rs:29-40`) performs
     the center crop that `SquarePaintable` did (274-350). Else render placeholder
     SVG icon (`audio-x-generic-symbolic` or `svg().path("icons/...")`) in a
     square box. No custom `gdk::Paintable`.
   - `load(&mut self, url, cx)` / `load_track(&mut self, video_id, url, cx)`:
     set `current_url`, bump `load_seq`, clear image or show placeholder if
     replacing a loaded one; check hit via `cover_store::cached_image(url,target)`
     and if hit set `image` + `cx.notify()` synchronously (no frame of stale art).
     Otherwise call `tasks.after(LOAD_SETTLE, ...)` equivalent inside a GPUI task:
     ```rust
     let seq = self.load_seq; let weak = cx.weak_entity();
     let net = self.net.clone();
     cx.spawn(async move |this, cx| {
         let timer = cx.background_executor().timer(LOAD_SETTLE);
         timer.await;
         // check still wanted before fetching
         let decoded = cover_store::load_decoded(&net, &url, Some(size)).await;
         let Some(decoded) = decoded else { /* mark failed */ return; };
         this.update(cx, |view, cx| {
             if view.load_seq == seq && view.current_url.as_deref() == Some(url.as_str()) {
                 let image = cover_store::to_render_image(decoded);
                 cover_store::remember_image(key, image.clone());
                 view.image = Some(image);
                 view.failed = false;
                 cx.notify();
             }
         }).ok();
     }).detach();
     ```
     `load_track` also does the `track_art()` extraction when downloaded (447-453)
     via a separate `net.spawn(spawn_blocking)` task; if track still matches on
     return, load local path.
   - `reload`/`clear`/`set_size`/`set_compact`: plain fields + `cx.notify()`;
     compact only shrinks when `base_size <= COMPACT_MAX_BASE` (matching 395-404).
   - `retry_failed`: replace thread-local `Vec<Weak<CoverImage>>` (165-167,
     498-502, 573-580) with either (a) a registry of `WeakEntity<CoverView>`
     in the root/cover module: `retry_failed(cx: &mut App)` upgrades each and
     reloads; or (b) each `CoverView` subscribes to the app's `Online` events
     and reloads itself on offline→online. Since `WeakEntity::update` needs
     `cx`, `retry_failed` takes `&mut App` (or make `CoverRegistry` a Global).
   - `set_placeholder(icon)` no longer manipulates a GTK image; store a
     placeholder icon key in state; placeholder is always drawn while `image`
     is None.
   - Callers: old `CoverImage::new/in_context/widget/load_track/load/clear`
     call sites (all GTK UI files being rewritten: `queue_panel.rs:18`,
     `song_list.rs:10`, `add_to_playlist.rs:19`, `track_row.rs:14`,
     `media_card.rs:12`, `cover_picture.rs:10`, `song_row.rs:14`,
     `pages/library.rs:17`, `artist.rs:23`, `explore.rs:16`, `playlist.rs:27`,
     `home.rs:14`, `player_bar.rs:16`, `preferences.rs:17`, `window.rs:20`,
     `onboarding.rs:206`) switch to `cx.new(|cx| CoverView::new(...))` and
     `Cached cover` reads via `cached_image`/`to_render_image`.
   - `cover_picture.rs`/`cover_view.rs` direct `load_texture`/`cached_texture`
     paths (`cover_picture.rs:78-90`, `window.rs:2521`, `preferences.rs:212,241,289`,
     `onboarding.rs:206`) become `load_decoded` + main-thread `RenderImage`
     conversion inside GPUI tasks.
   - `MPRIS` `save_square_jpeg` (`mpris.rs:785-812`) uses `image` crate now
     (load, min-side square center crop, upscale to `MIN_ART_SIZE` 512 with
     bilinear, JPEG quality 90), not `gdk_pixbuf`; `write_art_file`
     (`mpris.rs:766`) stays tokio + spawn_blocking.

Threading/cache summary: network/disk/decode stay on tokio (+`spawn_blocking`),
never on the UI thread; `RenderImage` creation and in-memory LRU are on the
GPUI main thread; disk cache path/key unchanged (shared with Python app);
`LOAD_SETTLE=90ms` debounces fast scroll/track changes; compare URL + load
sequence after every await so stale loads are dropped; retries on offline→online
use the same cache/disk rules.

---

## 7. Cargo.toml / build.rs / assets

### Dependencies

Baseline `Cargo.toml` on `gpui` branch (and current `ci-warm` stub) target:

- **Remove**: `gtk`/`gtk4` (`Cargo.toml:18`), `adw`/`libadwaita` (`:19`),
  `gio` (`:21` plus macOS target `:108`), `webkit6` target block (`:65-68`),
  `wry` target block (`:77-79`, no longer needed with GPUI login),
  `glib-build-tools` build-dependency (`:121-122`). Remove stale GNOME/GTK
  comments and `#[cfg]` blocks in Cargo.toml that mention GTK/WebKit.
- **Keep**: `gpui-kit = "1.2"` (current stub), `glib = "0.22"` (only for
  GStreamer/audio; note in comment), `gst`/`gst-audio`, `tokio`, `reqwest`,
  `async-channel`, `ytmusicapi`, `serde`, `image = "0.25.9"` (jpeg/png/webp),
  `rustypipe-botguard`, `libc` (bootstrap, sampler, downloads/naming), `windows`,
  macOS objc2 crates (minus GTK webview attachment references), `mpris-server`,
  rusqlite/lofty/etc., `embed-resource` build-dep.
- **Add direct deps** for replacements (versions already in `Cargo.lock`):
  `url = "2"` (file URI conversion), `dirs = "6"` or a tiny `platform_dirs`
  module (paths), `chrono = { version = "0.4", default-features = false, features = ["clock"] }`
  (download timestamp), `uuid = { version = "1", features = ["v4"] }` (Discord
  nonce), `base64 = "0.22"` (qqmusic + macOS keychain PEM), optionally
  `sys-locale = "0.3"` (i18n). `gpui-kit` default already brings `image`/text/
  asset deps; keep one `image` version.
- `wry` removal also lets the `[target.'cfg(any(windows, target_os = "macos"))'.dependencies]`
  table disappear entirely.

### build.rs

Current `build.rs` baseline (`gpui` branch) has `compile_translations`
(lines 10-51), `glib_build_tools::compile_resources` (lines 58-60), macOS
headerpad link arg (64-66), Windows `embed_resource` (69-81). On `ci-warm`
the gresource call is already removed; update the file header comment too.

- Keep `#[path = "src/i18n/po.rs"] mod po;` and `compile_translations()` as-is;
  it writes `$OUT_DIR/catalogs.rs` from `po/LINGUAS` + `po/mixtapes.pot` and
  emits `cargo:rerun-if-changed=po`, `src/i18n/po.rs`. Keep macOS/Windows blocks.
- Delete `glib_build_tools` usage and `rerun-if-changed=resources`; no
  GResource at runtime. Drop `resources/resources.gresource.xml` from the build
  (and eventually from the repo if packaging no longer references it);
  `resources/style.css` is GTK CSS and should be removed/retired once styling is
  ported (no longer compiled into binary).
- **SVG icon embedding**: build a GPUI `AssetSource` instead of GResource.
  Recommended: build.rs scans `assets/icons/**/*.svg`, emits
  `$OUT_DIR/icons.rs` as
  `pub static ICONS: &[(&str, &[u8])] = &[("audio-x-generic-symbolic.svg", include_bytes!(...)), ...];`
  keyed by file basename (and optionally relative hicolor path aliases), then
  `src/assets.rs`:
  ```rust
  pub struct MixtapesAssets;
  impl gpui::AssetSource for MixtapesAssets {
      fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
          let name = path.rsplit('/').next().unwrap_or(path);
          if let Some((_, bytes)) = ICONS.iter().find(|(n, _)| *n == name) {
              return Ok(Some(std::borrow::Cow::Borrowed(bytes)));
          }
          gpui_kit::assets::Assets.load(path) // Lucide/component icons
      }
      fn list(&self, path: &str) -> gpui::Result<Vec<gpui::SharedString>> {
          let mut out: Vec<_> = ICONS.iter().filter(|(n, _)| n.starts_with(path)).map(|(n, _)| (*n).into()).collect();
          out.extend(gpui_kit::assets::Assets.list(path)?);
          Ok(out)
      }
  }
  ```
  Register with `.with_assets(author::MixtapesAssets)` and render icons via
  `svg().path("icons/audio-x-generic-symbolic.svg")` or gpui-component
  `Icon::new(IconName)` for Lucide icons. Keep source SVGs under `assets/icons`
  (one copy, as README/Flatpak link to it); no XML preprocessing needed now
  (GResource `xml-stripblanks` only stripped blanks). Add
  `cargo:rerun-if-changed=assets/icons`. The app icon stays in
  `assets/icons/hicolor/scalable/apps/com.pocoguy.Muse.svg` for packaging;
  `build.rs` only embeds what `AssetSource` needs.

---

## 8. Step-by-step migration order

1. **Deps + build**: land §7 Cargo/build.rs cleanup (remove gtk/adw/gio/webkit6/wry/glib-build-tools; add url/dirs/chrono/uuid/base64; embed icons via `AssetSource`; keep translations; keep `glib` for audio only).
2. **Leaf backend de-GLib**: `model.rs` remove glib::Enum; path helpers (`file_uri`/`path_from_uri`) + `platform_dirs`/`paths.rs`; `i18n` language list; `discord` nonce; `downloads` timestamp; `net/history` cpn seed; `lyrics/providers/qqmusic` base64; `cover_effects` path helper. Delete `state/track_object.rs`; replace `state/media_object.rs` + `state/queue_entry.rs` with plain types; update tests.
3. **Player/state boundary**: add `Tasks`; finish plain `PlayerState` + `PlayerEvent` channel; change `Player::new` signature; replace all `glib::spawn_future_local`, `timeout_add_local_once`, `idle_add_local_once`, `glib::filename_to_uri`, `SourceId` per §2 table; add `PlayerHub`; keep `Player` Rc API stable; no glib/gtk imports in `player.rs`/`state/*`.
4. **Core services**: `online.rs` (`Tasks`), `ducking.rs`, `presence.rs` (hub subscriptions), `mpris.rs` (spawns/idles/quit/pixbuf → image + hub), `now_playing.rs`/`smtc.rs`/`macos.rs` (remove gtk/glib/gio usage), `tray.rs` (Windows `Tasks` + quit callback), `bootstrap.rs` (remove GSK/GDK, trim env); extract `cover_store.rs` and convert `cover.rs` backend; move `cover_effects.rs`/`color_utils.rs` to GTK-free modules.
5. **Auth/login**: implement GPUI `LoginView` per §5, replace `ui/login.rs` GTK/wry; rewrite startup auth watcher (`window.rs` logic) in the GPUI root; wire onboarding and preferences account/channel UI to the same view/API; delete WebKit/wry code and target deps.
6. **Main + window root**: rewrite `main.rs` boot inside `gpui_kit::application().run`; create services/PlayerHub/root; move `on_startup` order (`start`, `fill_liked_stubs`, `restore_session`, MPRIS, tray, presence, ducking) into GPUI init; replace `App` window field/Signals; implement link-argument handling and quit cleanup.
7. **UI shell + covers**: GPUI `Root`, `CoverView` with `RenderImage`, queue lists from `Vec<QueueEntry>`, appearance from `color_utils`/`cover_effects` into GPUI theme/RenderImage background (no CSS), then pages/widgets; port `demo.rs` incrementally (timers/tasks, root actions, screenshots) after basic playback works.
8. **Cleanup**: remove `ui/appearance.rs` CSS machinery, remaining GTK-only modules/files, `resources.gresource.xml`/`style.css` references, stale comments/docs; verify `rg 'gtk::|adw::|gio::|webkit6' src` returns only excluded/none, and `rg 'glib::' src` returns only `audio/mod.rs` (plus explicitly documented GStreamer-adjacent uses).
