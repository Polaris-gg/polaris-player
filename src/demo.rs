//! Demo harness: MIXTAPES_DEMO=1 stages a local queue for exercising playback
//! and navigation without signing in. The common MIXTAPES_DEMO_* switches
//! from the GTK app are honoured; GTK-only inspection steps are not.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::App;

use crate::core::CoreRef;
use crate::model::{Track, VideoId};
use crate::ui::root::{AppRoot, Tab};

const FALLBACK_URI: &str = "https://download.samplelib.com/mp3/sample-15s.mp3";
const AUDIO_EXTENSIONS: &[&str] = &["opus", "mp3", "m4a", "flac", "ogg", "wav"];

#[derive(Clone, Debug, Default)]
pub struct Demo {
    pub tracks: Vec<Track>,
    pub uris: HashMap<String, String>,
    pub autoplay: bool,
    pub queue: bool,
    pub expand: bool,
    pub tab: Option<String>,
    pub search: Option<String>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub quit_ms: Option<u64>,
    pub onboarding_ms: Option<u64>,
    pub whats_new_ms: Option<u64>,
    pub login: bool,
    pub playlist: Option<String>,
    pub artist: Option<String>,
    pub downloads: bool,
    pub uploads: Option<u64>,
    pub history: Option<u64>,
    pub snapshot: Option<PathBuf>,
}

pub fn from_env() -> Option<Demo> {
    if std::env::var("MIXTAPES_DEMO").ok().as_deref() != Some("1") {
        return None;
    }
    let sources: Vec<String> = match std::env::var("MIXTAPES_DEMO_URI") {
        Ok(list) => list.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect(),
        Err(_) => {
            let found = local_audio_files(3);
            if found.is_empty() { vec![FALLBACK_URI.to_owned()] } else { found }
        }
    };
    let mut tracks = Vec::new();
    let mut uris = HashMap::new();
    for (i, source) in sources.iter().enumerate() {
        let id = format!("demo:{}", i + 1);
        let (uri, title, artist) = describe(source);
        uris.insert(id.clone(), uri);
        tracks.push(Track { video_id: VideoId(id), title, artist, ..Track::default() });
    }
    if let Ok(list) = std::env::var("MIXTAPES_DEMO_VIDEO") {
        for video in list.split(',').map(str::trim).filter(|v| !v.is_empty()) {
            tracks.push(Track {
                video_id: VideoId(video.to_owned()),
                title: format!("YouTube {video}"),
                artist: "resolved by yt-dlp".to_owned(),
                thumb: Some(format!("https://i.ytimg.com/vi/{video}/hqdefault.jpg")),
                ..Track::default()
            });
        }
    }
    let env_ms = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    let flag = |name: &str| std::env::var(name).ok().as_deref() == Some("1");
    Some(Demo {
        tracks,
        uris,
        autoplay: flag("MIXTAPES_DEMO_AUTOPLAY"),
        queue: flag("MIXTAPES_DEMO_QUEUE"),
        expand: flag("MIXTAPES_DEMO_EXPAND") || env_ms("MIXTAPES_DEMO_EXPAND").is_some(),
        tab: std::env::var("MIXTAPES_DEMO_TAB").ok(),
        search: std::env::var("MIXTAPES_DEMO_SEARCH").ok(),
        width: std::env::var("MIXTAPES_DEMO_WIDTH").ok().and_then(|v| v.parse().ok()),
        height: std::env::var("MIXTAPES_DEMO_HEIGHT").ok().and_then(|v| v.parse().ok()),
        quit_ms: env_ms("MIXTAPES_DEMO_QUIT"),
        onboarding_ms: env_ms("MIXTAPES_DEMO_ONBOARDING"),
        whats_new_ms: env_ms("MIXTAPES_DEMO_WHATS_NEW"),
        login: flag("MIXTAPES_DEMO_LOGIN"),
        playlist: std::env::var("MIXTAPES_DEMO_PLAYLIST").ok(),
        artist: std::env::var("MIXTAPES_DEMO_ARTIST").ok(),
        downloads: flag("MIXTAPES_DEMO_DOWNLOADS"),
        uploads: env_ms("MIXTAPES_DEMO_UPLOADS"),
        history: env_ms("MIXTAPES_DEMO_HISTORY"),
        snapshot: std::env::var_os("MIXTAPES_DEMO_SNAPSHOT").map(PathBuf::from),
    })
}

/// Stage the queue and schedule the demo steps. Called after the window exists.
pub fn install(demo: &Demo, core: &CoreRef, root: &gpui_kit::Entity<AppRoot>, cx: &mut App) {
    tracing::info!(tracks = demo.tracks.len(), autoplay = demo.autoplay, "demo queue staged");
    if !demo.tracks.is_empty() {
        core.player.stage_tracks(demo.tracks.clone(), 0);
    }
    if demo.queue {
        let _ = root.update(cx, |root, cx| root.show_queue(true, cx));
    }
    if let Some(tab) = &demo.tab {
        let tab = match tab.to_ascii_lowercase().as_str() {
            "library" => Tab::Library,
            "search" | "explore" => Tab::Explore,
            _ => Tab::Home,
        };
        let _ = root.update(cx, |root, cx| root.select_tab(tab, cx));
    }
    if let Some(query) = demo.search.clone() {
        let weak = root.downgrade();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let _ = weak.update(cx, |root, cx| root.debug_search(&query, cx));
        })
        .detach();
    }
    if demo.autoplay {
        let player = core.player.clone();
        let weak = root.downgrade();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(3000)).await;
            let _ = weak.update(cx, |_root, _cx| {
                player.play();
            });
        })
        .detach();
    }
    if demo.expand {
        let weak = root.downgrade();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(5000)).await;
            let _ = weak.update(cx, |root, cx| root.set_expanded(true, cx));
        })
        .detach();
    }
    if demo.login {
        let weak = root.downgrade();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(800)).await;
            let _ = weak.update_in(cx, |root, window, cx| root.open_login_window(window, cx));
        })
        .detach();
    }
    if let Some(ms) = demo.onboarding_ms {
        let weak = root.downgrade();
        let core = core.clone();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(ms)).await;
            let _ = weak.update_in(cx, |_root, window, cx| {
                crate::ui::account_dialogs::open_onboarding(core.clone(), cx.entity(), window, cx);
            });
        })
        .detach();
    }
    if let Some(ms) = demo.whats_new_ms {
        let core = core.clone();
        let weak = root.downgrade();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(ms)).await;
            let _ = weak.update_in(cx, |_root, window, cx| {
                crate::ui::account_dialogs::open_release_notes(core.clone(), window, cx);
            });
        })
        .detach();
    }
    if let Some(id) = demo.playlist.clone() {
        let weak = root.downgrade();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let _ = weak.update(cx, |root, cx| root.open_playlist(id, String::new(), None, false, cx));
        })
        .detach();
    }
    if let Some(id) = demo.artist.clone() {
        let weak = root.downgrade();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let _ = weak.update(cx, |root, cx| root.open_artist(Some(id), String::new(), cx));
        })
        .detach();
    }
    if demo.downloads {
        let _ = root.update(cx, |root, cx| root.open_downloads(cx));
    }
    if let Some(ms) = demo.history {
        let weak = root.downgrade();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(ms)).await;
            let _ = weak.update(cx, |root, cx| root.open_history(cx));
        })
        .detach();
    }
    if let Some(ms) = demo.uploads {
        let weak = root.downgrade();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(ms)).await;
            let _ = weak.update(cx, |root, cx| root.open_uploads(cx));
        })
        .detach();
    }
    if let Some(ms) = demo.quit_ms {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(ms)).await;
            tracing::info!("demo: quitting");
            cx.update(|cx| cx.quit());
        })
        .detach();
    }
}

fn describe(source: &str) -> (String, String, String) {
    if source.contains("://") {
        let name = source.rsplit('/').next().unwrap_or(source).to_owned();
        return (source.to_owned(), name, "demo stream".to_owned());
    }
    let path = Path::new(source);
    let uri = glib::filename_to_uri(path, None).map(|u| u.to_string()).unwrap_or_else(|_| source.to_owned());
    let title = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| source.to_owned());
    let artist = path.parent().and_then(Path::file_name).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "local file".to_owned());
    (uri, title, artist)
}

fn local_audio_files(limit: usize) -> Vec<String> {
    let Some(music) = glib::user_special_dir(glib::UserDirectory::Music) else { return Vec::new() };
    let mut out = Vec::new();
    walk(&music, 0, limit, &mut out);
    out.sort();
    out
}

fn walk(dir: &Path, depth: usize, limit: usize, out: &mut Vec<String>) {
    if depth > 3 || out.len() >= limit {
        return;
    }
    let Ok(read) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = read.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for path in entries {
        if out.len() >= limit {
            return;
        }
        if path.is_dir() {
            walk(&path, depth + 1, limit, out);
        } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| AUDIO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())) {
            out.push(path.to_string_lossy().into_owned());
        }
    }
}
