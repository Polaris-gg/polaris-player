//! Cover art for GPUI.
//!
//! Fetches cover bytes on the tokio runtime, decodes and bounds them with the
//! `image` crate, and caches `gpui::Image` handles per (address, size). Widgets
//! call [`CoverCache::image_for_track`] / [`CoverCache::image`] while rendering:
//! a miss queues a load and returns `None` (the widget draws a placeholder);
//! when the load finishes every window is refreshed, which asks again and hits
//! the cache. No per-widget state or threading is needed.
//!
//! The pure helpers (`fetch_cover_bytes`, `track_cover_address`, the disk
//! cache) are also used by downloads, MPRIS and now-playing.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use gpui_kit::{px, AnyElement, App, AsyncApp, Hsla, Image as GpuiImage, ImageFormat as GpuiImageFormat, ObjectFit, Styled as _, StyledImage as _};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, ActiveTheme as _};
use gpui_kit::{div, img, prelude::*};

use crate::model::HttpAuth;
use crate::net::NetHandle;

/// How long a cover must stay wanted before it is fetched. Rows dragged past
/// by a scrollbar are bound for a frame or two; waiting keeps them from
/// queueing a request nobody will see.
const LOAD_SETTLE: std::time::Duration = std::time::Duration::from_millis(90);
/// Cover downloads at once.
static NET_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(6);
const CACHE_LIMIT: usize = 96;
/// Files kept in the disk cache. A cover at the size it is shown is about 10 KB.
const DISK_LIMIT: usize = 4000;

/// Where cover bytes are kept between runs. Set once at startup.
static DISK_DIR: OnceLock<PathBuf> = OnceLock::new();

type TrackArtLookup = Box<dyn Fn(&str) -> Option<PathBuf> + Send + Sync>;
type DownloadedLookup = Box<dyn Fn(&str) -> bool + Send + Sync>;
static TRACK_ART: OnceLock<(DownloadedLookup, TrackArtLookup, TrackArtLookup)> = OnceLock::new();

/// Install the lookups for a downloaded track's own cover, by video id.
pub fn set_track_art_lookup(
    downloaded: impl Fn(&str) -> bool + Send + Sync + 'static,
    cached: impl Fn(&str) -> Option<PathBuf> + Send + Sync + 'static,
    extract: impl Fn(&str) -> Option<PathBuf> + Send + Sync + 'static,
) {
    let _ = TRACK_ART.set((Box::new(downloaded), Box::new(cached), Box::new(extract)));
}

/// Whether the track has a downloaded file, and so a cover of its own.
pub fn is_downloaded(video_id: &str) -> bool {
    !video_id.is_empty() && TRACK_ART.get().is_some_and(|(downloaded, _, _)| downloaded(video_id))
}

/// The cover kept with a downloaded track, when it is already on disk.
pub fn cached_track_art(video_id: &str) -> Option<PathBuf> {
    if video_id.is_empty() || !is_downloaded(video_id) {
        return None;
    }
    TRACK_ART.get().and_then(|(_, cached, _)| cached(video_id))
}

/// The cover kept with a downloaded track, extracted from the file the first
/// time. Offline it is the only copy of the art that is sure to be there.
pub async fn track_art(net: &NetHandle, video_id: &str) -> Option<PathBuf> {
    if !is_downloaded(video_id) {
        return None;
    }
    if let Some(path) = cached_track_art(video_id) {
        return Some(path);
    }
    let id = video_id.to_owned();
    net.spawn(async move { tokio::task::spawn_blocking(move || TRACK_ART.get().and_then(|(_, _, extract)| extract(&id))).await.ok().flatten() })
        .await
        .ok()
        .flatten()
}

/// The address to draw for a track: its downloaded cover when there is one, else `url`.
pub async fn track_cover_address(net: &NetHandle, video_id: &str, url: &str) -> String {
    match track_art(net, video_id).await {
        Some(path) => path.to_string_lossy().into_owned(),
        None => url.to_owned(),
    }
}

/// Point the disk cache at `<cache>/covers` and trim it in the background.
pub fn init_disk_cache(cache_dir: &Path) {
    let dir = cache_dir.join("covers");
    if DISK_DIR.set(dir.clone()).is_err() {
        return;
    }
    std::thread::spawn(move || {
        let _ = std::fs::create_dir_all(&dir);
        let Ok(read) = std::fs::read_dir(&dir) else { return };
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = read
            .filter_map(|e| e.ok())
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
            .collect();
        if files.len() > DISK_LIMIT {
            files.sort();
            for (_, path) in &files[..files.len() - DISK_LIMIT] {
                let _ = std::fs::remove_file(path);
            }
        }
    });
}

/// The file a cover is kept in: a hash of its address without the query and
/// of the size asked for.
fn disk_path(url: &str, target: Option<u32>) -> Option<PathBuf> {
    let dir = DISK_DIR.get()?;
    Some(dir.join(format!("{}-{}", address_hash(url), target.unwrap_or(0))))
}

/// The largest copy of `url` kept on disk at any size but `skip`.
/// Size 0 is the full picture, so it ranks first.
fn disk_path_any_size(url: &str, skip: Option<u32>) -> Option<PathBuf> {
    let dir = DISK_DIR.get()?;
    let prefix = format!("{}-", address_hash(url));
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let size: u32 = name.strip_prefix(prefix.as_str())?.parse().ok()?;
            (Some(size) != skip).then(|| (if size == 0 { u32::MAX } else { size }, e.path()))
        })
        .max_by_key(|(size, _)| *size)
        .map(|(_, path)| path)
}

/// The largest copy of a remote cover kept on disk, for when the network is gone.
pub fn disk_copy(url: &str) -> Option<PathBuf> {
    disk_path_any_size(url, None)
}

/// The cache file name for a cover address. YouTube re-signs `sqp` and `rs` on
/// every request, so those two go.
fn address_hash(url: &str) -> String {
    use sha1::{Digest, Sha1};
    Sha1::digest(unsigned_address(url).as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn unsigned_address(url: &str) -> String {
    let Some((path, query)) = url.split_once('?') else { return url.to_owned() };
    let kept: Vec<&str> = query.split('&').filter(|param| !param.starts_with("sqp=") && !param.starts_with("rs=")).collect();
    if kept.is_empty() { path.to_owned() } else { format!("{path}?{}", kept.join("&")) }
}

/// Through a sibling tmp file, so a partial write is never read back as a cover.
async fn write_disk(path: &Path, bytes: &[u8]) {
    let tmp = path.with_extension("tmp");
    let write = async {
        tokio::fs::write(&tmp, bytes).await?;
        tokio::fs::rename(&tmp, path).await
    };
    if let Err(err) = write.await {
        tracing::debug!(%err, ?path, "cover not cached on disk");
    }
}

/// Bytes of the first address in the fallback chain that answers.
pub async fn fetch_cover_bytes(http: &reqwest::Client, auth: Option<&HttpAuth>, url: &str, target: Option<u32>) -> Option<Vec<u8>> {
    if let Some(path) = local_path(url) {
        return tokio::fs::read(path).await.ok().filter(|b| !b.is_empty());
    }
    if crate::net::offline::sealed() {
        return None;
    }
    for candidate in fallback_chain(url, target) {
        let mut request = http.get(&candidate);
        if let Some(auth) = auth.filter(|_| ["youtube.com", "ytimg.com", "googleusercontent.com", "ggpht.com"].iter().any(|d| candidate.contains(d))) {
            request = request.header("Cookie", auth.cookie.as_str()).header("User-Agent", auth.user_agent.as_str());
        }
        match request.send().await.and_then(|r| r.error_for_status()) {
            Ok(response) => match response.bytes().await {
                Ok(bytes) if !bytes.is_empty() => return Some(bytes.to_vec()),
                _ => continue,
            },
            Err(_) => continue,
        }
    }
    // Offline: whatever copy the disk cache kept.
    let path = disk_path(url, target).filter(|p| p.is_file()).or_else(|| disk_path_any_size(url, None))?;
    tokio::fs::read(path).await.ok().filter(|b| !b.is_empty())
}

/// Addresses to try in order: the upscaled form, the original, then each lower ytimg quality.
fn fallback_chain(url: &str, target: Option<u32>) -> Vec<String> {
    const QUALITIES: [&str; 5] = ["maxresdefault", "sddefault", "hqdefault", "mqdefault", "default"];
    let mut out = Vec::new();
    let mut push = |candidate: String| {
        if !out.contains(&candidate) {
            out.push(candidate);
        }
    };
    let upscaled = crate::ui::high_res_url(url, target);
    push(upscaled.clone());
    push(url.to_owned());
    for base in [upscaled, url.to_owned()] {
        if base.contains("i.ytimg.com") {
            if let Some(pos) = QUALITIES.iter().position(|q| base.contains(q)) {
                for lower in &QUALITIES[pos + 1..] {
                    push(base.replace(QUALITIES[pos], *lower));
                }
            }
        }
    }
    out
}

fn local_path(url: &str) -> Option<PathBuf> {
    if url.starts_with("file://") {
        return glib::filename_from_uri(url).ok().map(|(path, _)| path);
    }
    Path::new(url).is_absolute().then(|| PathBuf::from(url))
}

/// Delete the disk copies of a cover, at every size.
pub fn forget_texture(url: &str) {
    if let Some(dir) = DISK_DIR.get() {
        let prefix = format!("{}-", address_hash(url));
        if let Ok(read) = std::fs::read_dir(dir) {
            for entry in read.filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().starts_with(prefix.as_str())) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// Decode, then shrink and centre-crop to what the widget can show (twice the
/// target for HiDPI). Returns the bytes to hand to GPUI plus the disk copies.
fn decode_bounded(bytes: Vec<u8>, target: Option<u32>) -> Result<(Vec<u8>, GpuiImageFormat), String> {
    let decoded = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    let image = match target {
        Some(t) => {
            let side = (t.max(1) * 2).min(2048);
            decoded.resize_to_fill(side, side, image::imageops::FilterType::CatmullRom)
        }
        None => decoded,
    };
    let mut out = Vec::new();
    if image.color().has_alpha() {
        image.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).map_err(|e| e.to_string())?;
        Ok((out, GpuiImageFormat::Png))
    } else {
        image.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg).map_err(|e| e.to_string())?;
        Ok((out, GpuiImageFormat::Jpeg))
    }
}

enum Entry {
    Ready(Arc<GpuiImage>),
    Missing,
}

struct Inner {
    net: NetHandle,
    async_cx: AsyncApp,
    cache: RefCell<HashMap<String, Entry>>,
    order: RefCell<VecDeque<String>>,
    loading: RefCell<HashSet<String>>,
    failed: RefCell<HashSet<String>>,
}

/// Shared cover cache. Cloning is cheap (`Rc`).
#[derive(Clone)]
pub struct CoverCache {
    inner: Rc<Inner>,
}

impl CoverCache {
    pub fn new(net: NetHandle, cx: &mut App) -> Self {
        Self {
            inner: Rc::new(Inner {
                net,
                async_cx: cx.to_async(),
                cache: RefCell::new(HashMap::new()),
                order: RefCell::new(VecDeque::new()),
                loading: RefCell::new(HashSet::new()),
                failed: RefCell::new(HashSet::new()),
            }),
        }
    }

    fn key(url: &str, target: Option<u32>) -> String {
        format!("{url}\n{}", target.unwrap_or(0))
    }

    /// Look up a cover; starts a load on a miss. Safe to call every frame.
    pub fn image(&self, url: &str, target: Option<u32>) -> Option<Arc<GpuiImage>> {
        if url.is_empty() {
            return None;
        }
        let key = Self::key(url, target);
        if let Some(entry) = self.inner.cache.borrow().get(&key) {
            return match entry {
                Entry::Ready(image) => Some(image.clone()),
                Entry::Missing => None,
            };
        }
        self.request(url.to_owned(), target, key, false);
        None
    }

    /// Cover for a track: its downloaded art when present, else `url`.
    pub fn image_for_track(&self, video_id: &str, url: &str, target: Option<u32>) -> Option<Arc<GpuiImage>> {
        if !video_id.is_empty() {
            if let Some(path) = cached_track_art(video_id) {
                return self.image(&path.to_string_lossy(), target);
            }
            if is_downloaded(video_id) && self.inner.cache.borrow().get(&Self::key(url, target)).is_none() {
                // Downloaded before the cover was kept: extract it once, then refresh.
                let id = video_id.to_owned();
                let net = self.inner.net.clone();
                let inner = self.inner.clone();
                let url_key = url.to_owned();
                self.inner.async_cx.clone().spawn(async move |cx| {
                    if let Some(path) = track_art(&net, &id).await {
                        let address = path.to_string_lossy().into_owned();
                        if url_key.is_empty() || inner.cache.borrow().contains_key(&CoverCache::key(&url_key, target)) {
                            let _ = cx.update(|cx| cx.refresh_windows());
                        } else {
                            let net_for_load = net.clone();
                            let address_for_load = address.clone();
                            let bytes = net
                                .spawn(async move { load_address(&net_for_load, &address_for_load, target, true).await })
                                .await
                                .unwrap_or_else(|err| Err(err.to_string()));
                            if let Ok((encoded, format)) = bytes {
                                inner.insert(CoverCache::key(&address, target), Arc::new(GpuiImage::from_bytes(format, encoded)));
                                let _ = cx.update(|cx| cx.refresh_windows());
                            }
                        }
                    }
                }).detach();
            }
        }
        self.image(url, target)
    }

    fn request(&self, url: String, target: Option<u32>, key: String, force: bool) {
        if !force && (self.inner.loading.borrow().contains(&key) || self.inner.failed.borrow().contains(&key)) {
            return;
        }
        self.inner.loading.borrow_mut().insert(key.clone());
        self.inner.failed.borrow_mut().remove(&key);
        let inner = self.inner.clone();
        let async_cx = self.inner.async_cx.clone();
        async_cx
            .spawn(async move |cx| {
                // Let the layout settle before paying for a cover that scrolled by.
                cx.background_executor().timer(LOAD_SETTLE).await;
                let net_for_load = inner.net.clone();
                let url_for_load = url.clone();
                let result = inner
                    .net
                    .spawn(async move { load_address(&net_for_load, &url_for_load, target, force).await })
                    .await
                    .unwrap_or_else(|err| Err(err.to_string()));
                inner.loading.borrow_mut().remove(&key);
                match result {
                    Ok((encoded, format)) => {
                        inner.insert(key, Arc::new(GpuiImage::from_bytes(format, encoded)));
                    }
                    Err(err) => {
                        tracing::debug!(%err, %url, "cover load failed");
                        inner.failed.borrow_mut().insert(key.clone());
                        inner.cache.borrow_mut().insert(key, Entry::Missing);
                    }
                }
                let _ = cx.update(|cx| cx.refresh_windows());
            })
            .detach();
    }

    /// Drop the in-memory and disk copies of an address, e.g. after a cover was edited.
    pub fn forget(&self, url: &str) {
        forget_texture(url);
        let prefix = format!("{url}\n");
        let mut cache = self.inner.cache.borrow_mut();
        let mut order = self.inner.order.borrow_mut();
        order.retain(|key| {
            if key.starts_with(&prefix) {
                cache.remove(key);
                false
            } else {
                true
            }
        });
        drop(order);
        drop(cache);
        self.inner.failed.borrow_mut().retain(|key| !key.starts_with(&prefix));
    }

    /// Try every cover that failed once the network is back.
    pub fn retry_failed(&self) {
        let failed: Vec<String> = self.inner.failed.borrow_mut().drain().collect();
        let mut cache = self.inner.cache.borrow_mut();
        for key in &failed {
            cache.remove(key);
        }
        drop(cache);
        self.inner.async_cx.clone().update(|cx| cx.refresh_windows());
    }

    /// Pre-load an address (used by the cover view / queue preloading).
    pub fn preload(&self, url: &str, target: Option<u32>) {
        if url.is_empty() {
            return;
        }
        let key = Self::key(url, target);
        if self.inner.cache.borrow().contains_key(&key) || self.inner.loading.borrow().contains(&key) {
            return;
        }
        self.request(url.to_owned(), target, key, false);
    }
}

impl Inner {
    fn insert(&self, key: String, image: Arc<GpuiImage>) {
        let mut cache = self.cache.borrow_mut();
        let mut order = self.order.borrow_mut();
        while cache.len() >= CACHE_LIMIT {
            let Some(oldest) = order.pop_front() else {
                cache.clear();
                break;
            };
            cache.remove(&oldest);
        }
        if cache.insert(key.clone(), Entry::Ready(image)).is_none() {
            order.push_back(key);
        }
    }
}

async fn load_address(net: &NetHandle, url: &str, target: Option<u32>, force_disk: bool) -> Result<(Vec<u8>, GpuiImageFormat), String> {
    // A local path or file:// URL never touches the network.
    if let Some(path) = local_path(url) {
        let bytes = tokio::fs::read(&path).await.map_err(|e| e.to_string())?;
        return tokio::task::spawn_blocking(move || decode_bounded(bytes, target)).await.map_err(|e| e.to_string())?;
    }
    let disk = disk_path(url, target);
    if !force_disk {
        if let Some(path) = &disk {
            if let Ok(bytes) = tokio::fs::read(path).await {
                if let Ok(decoded) = tokio::task::spawn_blocking(move || decode_bounded(bytes, target)).await {
                    return decoded;
                }
                let _ = tokio::fs::remove_file(path).await;
            }
        }
    }
    let _slot = NET_SLOTS.acquire().await;
    let http = net.client().http().clone();
    let auth = net.client().media_auth();
    let bytes = fetch_cover_bytes(&http, auth.as_ref(), url, target).await.ok_or_else(|| "no cover bytes".to_owned())?;
    let decoded = tokio::task::spawn_blocking(move || decode_bounded(bytes, target)).await.map_err(|e| e.to_string())??;
    if let Some(path) = &disk {
        write_disk(path, &decoded.0).await;
    }
    Ok(decoded)
}

/// Render a square cover (or a music-note placeholder while it loads or fails).
/// Rounded corners and cover-fit cropping match the GTK `SquarePaintable`.
pub fn cover_art(cache: &CoverCache, url: &str, video_id: &str, size: f32, radius: f32, placeholder_bg: Hsla, placeholder_fg: Hsla) -> AnyElement {
    let target = size.max(1.0).round() as u32;
    if let Some(image) = cache.image_for_track(video_id, url, Some(target)) {
        return img(image)
            .size(px(size))
            .rounded(px(radius))
            .object_fit(ObjectFit::Cover)
            .flex_none()
            .into_any_element();
    }
    div()
        .size(px(size))
        .flex_none()
        .rounded(px(radius))
        .bg(placeholder_bg)
        .flex()
        .items_center()
        .justify_center()
        .child(Icon::new(IconName::Music).size(px((size * 0.38).clamp(12.0, 96.0))).text_color(placeholder_fg))
        .into_any_element()
}

/// Convenience for places that only have a [`gpui_kit::Context`] and need no placeholder color choice.
pub fn cover_art_themed(cache: &CoverCache, url: &str, video_id: &str, size: f32, radius: f32, cx: &App) -> AnyElement {
    let theme = crate::ui::theme::theme(cx);
    cover_art(cache, url, video_id, size, radius, theme.card_bg, theme.dim_fg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_covers_keep_their_query_in_the_cache_key() {
        let a = unsigned_address("https://i.ytimg.com/vi/x/ol?sqp=1&rs=2");
        let b = unsigned_address("https://i.ytimg.com/vi/x/ol?sqp=3&rs=4");
        assert_eq!(a, b);
        let c = unsigned_address("https://music.youtube.com/image/mixart?r=abc&sqp=1");
        let d = unsigned_address("https://music.youtube.com/image/mixart?r=def&sqp=1");
        assert_ne!(c, d);
    }

    #[test]
    fn fallback_chain_walks_down_qualities() {
        let chain = fallback_chain("https://i.ytimg.com/vi/id/maxresdefault.jpg", Some(56));
        assert!(chain.iter().any(|u| u.contains("hqdefault")));
        assert_eq!(chain.iter().filter(|u| u.as_str() == "https://i.ytimg.com/vi/id/maxresdefault.jpg").count(), 1);
    }
}
