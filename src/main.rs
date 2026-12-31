//! Polaris Player entry point: a GPUI desktop music player.
//!
//! Boot order:
//! 1. process tunables before any thread exists,
//! 2. logging and translations,
//! 3. GStreamer, the tokio runtime and the audio thread,
//! 4. the GPUI application, which owns the main thread and every window.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[macro_use]
mod i18n;

mod audio;
mod bootstrap;
mod core;
mod demo;
mod discord;
mod downloads;
#[cfg(target_os = "linux")]
mod ducking;
mod local_library;
mod lyrics;
mod model;
#[cfg_attr(target_os = "macos", path = "now_playing.rs")]
#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), path = "smtc.rs")]
mod mpris;
mod net;
mod paths;
mod player;
mod presence;
mod queue;
mod scrobbler;
mod session;
mod state;
mod tasks;
mod tray;
mod ui;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::*;

use crate::core::{Core, PlayerHub};
#[cfg(target_os = "linux")]
use crate::mpris::Mpris;
use crate::paths::Paths;
use crate::player::Player;
use crate::ui::cover::CoverCache;
use crate::ui::root::AppRoot;
use crate::ui::theme::AppTheme;

fn main() {
    bootstrap::cap_malloc_arenas();
    bootstrap::raise_fd_limit();
    bootstrap::prefer_bundled_programs();
    bootstrap::use_bundled_runtime();
    bootstrap::set_app_user_model_id();
    bootstrap::register_link_scheme();

    let paths = Paths::discover();
    bootstrap::init_logging(&paths);
    i18n::init(&paths);

    if let Err(err) = gst::init() {
        eprintln!("GStreamer init failed: {err}");
        std::process::exit(1);
    }

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .thread_name("polaris-player-net")
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("tokio runtime failed: {err}");
            std::process::exit(1);
        }
    };

    net::offline::init(&paths);
    let mut net = match net::NetHandle::new(runtime.handle().clone(), &paths) {
        Ok(net) => net,
        Err(err) => {
            eprintln!("network client failed: {err:#}");
            std::process::exit(1);
        }
    };
    let demo = demo::from_env();
    if let Some(demo) = &demo {
        let inner = net.resolver().clone();
        net = net.with_resolver(Arc::new(net::stream::DemoResolver::new(inner, demo.uris.clone())));
    }
    let initial_width = demo.as_ref().and_then(|d| d.width).unwrap_or(1040.0);
    let initial_height = demo.as_ref().and_then(|d| d.height).unwrap_or(700.0);

    let (audio, audio_events) = match audio::spawn() {
        Ok(pair) => pair,
        Err(err) => {
            eprintln!("audio engine failed: {err:#}");
            std::process::exit(1);
        }
    };

    net::twins::init(&paths);
    net::loudness::init(&paths);
    let lyrics = lyrics::Lyrics::new(&paths, net.client().http().clone(), net.client().clone());
    let (downloads, download_events) = downloads::Downloads::new(paths.clone(), net.clone(), lyrics.clone());
    let publish = demo.is_none() || std::env::var_os("MIXTAPES_DEMO_PRESENCE").is_some();
    let scrobbler = scrobbler::Scrobbler::start(&paths, runtime.handle());
    scrobbler.set_muted(!publish);
    let local = local_library::LocalLibrary::open(&paths);
    let online = net::online::Online::new(net.clone(), paths.clone());

    let player = Player::new(net.clone(), downloads.clone(), local.clone(), audio, audio_events, &paths);
    let player_shutdown = player.clone();
    let scrobbler_shutdown = scrobbler.clone();
    #[cfg(target_os = "linux")]
    let mpris_slot: Rc<RefCell<Option<Rc<Mpris>>>> = Rc::new(RefCell::new(None));
    #[cfg(target_os = "linux")]
    let mpris_slot_for_app = mpris_slot.clone();

    let discord = Arc::new(discord::Discord::new(publish && discord::enabled_pref(&paths.read_prefs())));
    let discord_shutdown = discord.clone();

    gpui_kit::application().with_assets(ui::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        tasks::init(cx);
        bootstrap::load_gpui_fonts(cx);

        ui::cover::init_disk_cache(&paths.cache_dir);
        {
            let (downloaded, cached, extract) = (downloads.clone(), downloads.clone(), downloads.clone());
            ui::cover::set_track_art_lookup(move |id| downloaded.is_downloaded(id), move |id| cached.cached_cover(id), move |id| extract.extract_cover(id));
        }

        // Initial colour scheme before any widget is laid out.
        {
            let prefs = paths.read_prefs();
            let system_dark = matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
            let dark = match prefs.get("color_scheme").and_then(|v| v.as_str()).unwrap_or("default") {
                "dark" => true,
                "light" => false,
                _ => system_dark,
            };
            AppTheme::build(dark, None, None, false, false).install(cx);
        }

        player.start();
        {
            let prefs = paths.read_prefs();
            if !prefs.get("force_offline").and_then(|v| v.as_bool()).unwrap_or(false) {
                player.fill_liked_stubs();
            }
            player.restore_session(prefs.get("autoplay_on_start").and_then(|v| v.as_bool()).unwrap_or(false));
        }

        let hub = cx.new(|cx| PlayerHub::new(player.clone(), cx));
        let cover = CoverCache::new(net.clone(), cx);
        let core = Rc::new(Core {
            player,
            hub,
            net: net.clone(),
            paths: paths.clone(),
            online: online.clone(),
            downloads: downloads.clone(),
            lyrics: lyrics.clone(),
            local: local.clone(),
            scrobbler: scrobbler.clone(),
            discord: discord.clone(),
            cover,
            download_events: RefCell::new(Some(download_events)),
            demo,
        });

        presence::wire(&core);
        let async_cx = cx.to_async();
        #[cfg(target_os = "linux")]
        {
            *mpris_slot_for_app.borrow_mut() = Some(Mpris::start(&core, async_cx.clone()));
            ducking::start(&core);
        }
        tray::start(&core, async_cx.clone());

        let bounds = Bounds::centered(None, size(px(initial_width as f32), px(initial_height as f32)), cx);
        let window_icon = image::load_from_memory(include_bytes!("../assets/polaris/icon.png"))
            .ok()
            .map(|img| Arc::new(img.to_rgba8()));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("Polaris Player".into()), ..Default::default() }),
            window_min_size: Some(size(px(420.0), px(480.0))),
            app_id: Some("fun.staraep.PolarisPlayer".into()),
            icon: window_icon,
            window_background: WindowBackgroundAppearance::Opaque,
            ..Default::default()
        };
        let core_for_window = core.clone();
        cx.on_window_closed(|cx, _id| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        gpui_kit::open_window(options, cx, move |window, cx| {
            let core = core_for_window.clone();
            let view = cx.new(|cx| AppRoot::new(core.clone(), window, cx));
            let core_close = core.clone();
            window.on_window_should_close(cx, move |window, _cx| {
                let prefs = core_close.paths.read_prefs();
                let background = prefs.get("background_play").and_then(|v| v.as_bool()).unwrap_or(true);
                let state = core_close.player.state();
                if background && state.queue_length() > 0 && state.current_index() >= 0 {
                    window.minimize_window();
                    false
                } else {
                    true
                }
            });
            if let Some(demo) = &core.demo {
                demo::install(demo, &core, &view, cx);
            }
            view
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });

    #[cfg(target_os = "linux")]
    if let Some(mpris) = mpris_slot.borrow_mut().take() {
        mpris.shutdown();
    }
    tray::stop();
    scrobbler_shutdown.stop();
    discord_shutdown.stop();
    player_shutdown.shutdown();
    runtime.shutdown_timeout(Duration::from_secs(2));
}
