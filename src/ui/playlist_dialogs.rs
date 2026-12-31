//! Playlist dialogs: add to playlist, create playlist, edit playlist and the
//! square cover crop dialog.
//!
//! Every dialog creates its input/state entities before opening and keeps its
//! render closure cheap and idempotent. Add-to-playlist and the edit form are
//! small GPUI entities rendered inside the dialog; create renders a single
//! form entity. All list and form mutations notify through the entity.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::radio::Radio;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::CoreRef;
use crate::local_library::is_local;
use crate::model::{MediaItem, Track};
use crate::net::library;
use crate::net::playlists;
use crate::net::ytmusic::{AuthState, NetError};
use crate::paths::Paths;
use crate::ui::components::{icon, muted};
use crate::ui::cover::{cover_art_themed, forget_texture};
use crate::ui::pages::playlist::PlaylistPage;
use crate::ui::root::AppRoot;
use crate::ui::theme::{AppTheme, theme, theme_for};

// -- recents -----------------------------------------------------------------

fn recents_path(paths: &Paths) -> PathBuf {
    paths.cache_dir.join("playlist_recents.json")
}

fn load_recents(paths: &Paths) -> HashMap<String, i64> {
    std::fs::read_to_string(recents_path(paths))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn mark_playlist_used(paths: &Paths, playlist_id: &str) {
    if playlist_id.is_empty() {
        return;
    }
    let mut recents = load_recents(paths);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    recents.insert(playlist_id.to_owned(), now);
    if recents.len() > 200 {
        let mut entries: Vec<(String, i64)> = recents.into_iter().collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.1));
        entries.truncate(200);
        recents = entries.into_iter().collect();
    }
    let path = recents_path(paths);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if let Ok(text) = serde_json::to_string(&recents) {
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

fn account_name(core: &CoreRef) -> Option<String> {
    match core.net.client().auth_state() {
        AuthState::Authenticated(info) => Some(info.name),
        _ => None,
    }
}

// -- add to playlist ---------------------------------------------------------

pub fn open_add_to_playlist(
    core: CoreRef,
    root: Entity<AppRoot>,
    tracks: Vec<Track>,
    window: &mut Window,
    cx: &mut App,
) {
    let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search playlists…"));
    let body =
        cx.new(|cx| AddToPlaylistBody::new(core.clone(), root.clone(), tracks.clone(), search, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Add to Playlist")
            .w(px(420.0))
            .child(body.clone())
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label("Close"))),
            )
            .on_cancel(|_, _, _| true)
            .overlay_closable(true)
    });
}

struct AddToPlaylistBody {
    core: CoreRef,
    root: Entity<AppRoot>,
    tracks: Vec<Track>,
    search: Entity<InputState>,
    query: String,
    local: Vec<MediaItem>,
    online: Vec<MediaItem>,
    recents: HashMap<String, i64>,
    _search_sub: Subscription,
}

impl AddToPlaylistBody {
    fn new(
        core: CoreRef,
        root: Entity<AppRoot>,
        tracks: Vec<Track>,
        search: Entity<InputState>,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_sub = cx.subscribe(&search, |this: &mut Self, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = state.read(cx).value().to_string();
                cx.notify();
            }
        });
        let local = core.local.playlist_items();
        let cached = core.net.caches().library_playlists();
        let signed_in = core.net.client().is_authenticated();
        let mut online = if cached.is_empty() {
            Vec::new()
        } else {
            playlists::editable_playlists(&cached, account_name(&core).as_deref())
        };
        if cached.is_empty() && signed_in {
            let api = core.net.client().api();
            let handle = core.net.spawn(library::library_playlists(api));
            let core_for_task = core.clone();
            cx.spawn(async move |this, cx| {
                let fetched = match handle.await {
                    Ok(Ok(list)) => Some(list),
                    _ => None,
                };
                let Some(list) = fetched else {
                    return;
                };
                if !list.is_empty() {
                    core_for_task
                        .net
                        .caches()
                        .set_library_playlists(list.clone());
                }
                let editable =
                    playlists::editable_playlists(&list, account_name(&core_for_task).as_deref());
                let _ = this.update(cx, |body, cx| {
                    body.online = editable;
                    cx.notify();
                });
            })
            .detach();
        }
        let recents = load_recents(&core.paths);
        Self {
            core,
            root,
            tracks,
            search,
            query: String::new(),
            local,
            online: std::mem::take(&mut online),
            recents,
            _search_sub: search_sub,
        }
    }

    fn add_to(
        &mut self,
        playlist_id: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tracks: Vec<Track> = self
            .tracks
            .iter()
            .filter(|track| !track.video_id.as_str().is_empty())
            .cloned()
            .collect();
        if playlist_id.is_empty() || tracks.is_empty() {
            window.close_dialog(cx);
            return;
        }
        mark_playlist_used(&self.core.paths, &playlist_id);
        let count = tracks.len();
        if is_local(&playlist_id) {
            let added = self.core.local.add_tracks(&playlist_id, &tracks);
            let message = match (added, count) {
                (0, _) => "Already in that playlist".to_owned(),
                (1, 1) => format!("Added to {name}"),
                (added, _) => format!("Added {added} tracks to {name}"),
            };
            let root = self.root.clone();
            root.update(cx, |root, cx| {
                root.toast(message, cx);
                root.refresh_library(cx);
            });
            window.close_dialog(cx);
            return;
        }
        let ids: Vec<String> = tracks
            .iter()
            .map(|track| track.video_id.0.clone())
            .collect();
        let api = self.core.net.client().api();
        let pid = playlist_id.clone();
        let handle = self.core.net.spawn(async move {
            playlists::add_playlist_items(&api, &pid, ids, None, false).await
        });
        let root = self.root.clone();
        cx.spawn(async move |_this, cx| {
            let message = match handle.await {
                Ok(Ok(())) => {
                    if count > 1 {
                        format!("Added {count} tracks to {name}")
                    } else {
                        format!("Added to {name}")
                    }
                }
                _ => "Failed to add to playlist".to_owned(),
            };
            cx.update(|cx| {
                root.update(cx, |root, cx| root.toast(message, cx));
            });
        })
        .detach();
        window.close_dialog(cx);
    }
}

impl Render for AddToPlaylistBody {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme_for(cx);
        let query = self.query.trim().to_lowercase();
        let mut targets: Vec<(MediaItem, bool)> = Vec::new();
        for item in &self.local {
            targets.push((item.clone(), true));
        }
        for item in &self.online {
            targets.push((item.clone(), false));
        }
        let recents = self.recents.clone();
        targets.sort_by_key(|(item, _)| {
            std::cmp::Reverse(recents.get(&item.id).copied().unwrap_or(0))
        });
        let targets: Vec<(MediaItem, bool)> = targets
            .into_iter()
            .filter(|(item, _)| query.is_empty() || item.title.to_lowercase().contains(&query))
            .collect();
        let empty = targets.is_empty();
        let hover_bg = theme.hover;
        let rows = targets
            .into_iter()
            .map(|(item, _local)| {
                let id = item.id.clone();
                let title = item.title.clone();
                let subtitle = item.count.clone().unwrap_or_else(|| "Playlist".to_owned());
                let cover = cover_art_themed(
                    &self.core.cover,
                    item.thumb.as_deref().unwrap_or(""),
                    &item.id,
                    36.0,
                    6.0,
                    cx,
                );
                div()
                    .id(format!("add-to-playlist-target-{id}"))
                    .h_flex()
                    .gap_2()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover_bg))
                    .child(cover)
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .text_color(theme.fg)
                                    .truncate()
                                    .child(item.title.clone()),
                            )
                            .child(muted(subtitle, 11.0, &theme)),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.add_to(id.clone(), title.clone(), window, cx);
                    }))
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        let hover_bg_new = theme.hover;
        let new_row = div()
            .id("add-to-playlist-new")
            .h_flex()
            .gap_2()
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(8.0))
            .cursor_pointer()
            .bg(theme.card_bg)
            .hover(move |style| style.bg(hover_bg_new))
            .child(icon(IconName::ListPlus, 16.0, theme.accent_text))
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(theme.fg)
                    .child("New Playlist"),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                let core = this.core.clone();
                let root = this.root.clone();
                window.close_dialog(cx);
                open_create_playlist(core, root, window, cx);
            }));

        div()
            .v_flex()
            .gap_2()
            .w_full()
            .child(
                Input::new(&self.search)
                    .id("add-to-playlist-search")
                    .w_full()
                    .cleanable(true)
                    .prefix(IconName::Search),
            )
            .child(
                div()
                    .id("add-to-playlist-list")
                    .v_flex()
                    .gap_1()
                    .w_full()
                    .min_h(px(120.0))
                    .max_h(px(320.0))
                    .overflow_y_scroll()
                    .when(empty, |el| {
                        el.child(div().py(px(20.0)).text_center().child(muted(
                            "No playlists",
                            13.0,
                            &theme,
                        )))
                    })
                    .children(rows),
            )
            .child(new_row)
    }
}

// -- create playlist ---------------------------------------------------------

pub fn open_create_playlist(
    core: CoreRef,
    root: Entity<AppRoot>,
    window: &mut Window,
    cx: &mut App,
) {
    let title = cx.new(|cx| InputState::new(window, cx).placeholder("Playlist title"));
    let description = cx.new(|cx| InputState::new(window, cx).placeholder("Description"));
    let form = cx.new(|cx| {
        CreateForm::new(
            core.clone(),
            root.clone(),
            title.clone(),
            description.clone(),
        )
    });
    let initial_focus = Rc::new(Cell::new(true));
    let form_for_dialog = form.clone();
    let title_for_focus = title.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        if initial_focus.replace(false) {
            title_for_focus.update(cx, |state, cx| state.focus(window, cx));
        }
        let child = form_for_dialog.clone();
        let on_ok_form = form_for_dialog.clone();
        let core = core.clone();
        let root = root.clone();
        dialog
            .title("New Playlist")
            .w(px(440.0))
            .child(child)
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label("Cancel")))
                    .child(
                        DialogAction::new().child(
                            Button::new("create-playlist-save")
                                .label("Create")
                                .primary(),
                        ),
                    ),
            )
            .on_cancel(|_, _, _| true)
            .on_ok(move |_, _window, cx| create_playlist_from_form(&on_ok_form, &core, &root, cx))
            .overlay_closable(true)
    });
}

struct CreateForm {
    title: Entity<InputState>,
    description: Entity<InputState>,
    privacy: usize,
    save_to_online: bool,
    signed_in: bool,
}

impl CreateForm {
    fn new(
        core: CoreRef,
        _root: Entity<AppRoot>,
        title: Entity<InputState>,
        description: Entity<InputState>,
    ) -> Self {
        let signed_in = core.net.client().is_authenticated();
        Self {
            title,
            description,
            privacy: 1,
            save_to_online: signed_in,
            signed_in,
        }
    }
}

impl Render for CreateForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme_for(cx);
        let public = Radio::new("create-privacy-public")
            .label("Public")
            .checked(self.privacy == 0)
            .on_click(cx.listener(|this, _: &bool, _, cx| {
                this.privacy = 0;
                cx.notify();
            }));
        let private = Radio::new("create-privacy-private")
            .label("Private")
            .checked(self.privacy == 1)
            .on_click(cx.listener(|this, _: &bool, _, cx| {
                this.privacy = 1;
                cx.notify();
            }));
        let unlisted = Radio::new("create-privacy-unlisted")
            .label("Unlisted")
            .checked(self.privacy == 2)
            .on_click(cx.listener(|this, _: &bool, _, cx| {
                this.privacy = 2;
                cx.notify();
            }));
        let online = Radio::new("create-where-online")
            .label("YouTube Music")
            .checked(self.save_to_online)
            .on_click(cx.listener(|this, _: &bool, _, cx| {
                this.save_to_online = true;
                cx.notify();
            }));
        let device = Radio::new("create-where-local")
            .label("This device")
            .checked(!self.save_to_online)
            .on_click(cx.listener(|this, _: &bool, _, cx| {
                this.save_to_online = false;
                cx.notify();
            }));

        div()
            .v_flex()
            .gap_3()
            .w_full()
            .child(field_label("Title", &theme))
            .child(Input::new(&self.title).id("create-playlist-title").w_full())
            .child(field_label("Description", &theme))
            .child(
                Input::new(&self.description)
                    .id("create-playlist-description")
                    .w_full(),
            )
            .when(self.signed_in, |el| {
                el.child(field_label("Save To", &theme)).child(
                    div()
                        .h_flex()
                        .gap_4()
                        .items_center()
                        .child(online)
                        .child(device),
                )
            })
            .when(self.save_to_online, |el| {
                el.child(field_label("Visibility", &theme)).child(
                    div()
                        .h_flex()
                        .gap_4()
                        .items_center()
                        .child(public)
                        .child(private)
                        .child(unlisted),
                )
            })
    }
}

fn field_label(label: &'static str, theme: &AppTheme) -> Div {
    div()
        .text_size(px(12.0))
        .text_color(theme.dim_fg)
        .child(label)
}

fn create_playlist_from_form(
    form: &Entity<CreateForm>,
    core: &CoreRef,
    root: &Entity<AppRoot>,
    cx: &mut App,
) -> bool {
    let (title_value, description_value, save_to_online, privacy, signed_in) = {
        let form_ref = form.read(cx);
        let title = form_ref.title.read(cx).value().trim().to_string();
        let description = form_ref.description.read(cx).value().trim().to_string();
        (
            title,
            description,
            form_ref.save_to_online,
            form_ref.privacy,
            form_ref.signed_in,
        )
    };
    if title_value.is_empty() {
        return false;
    }
    let privacy_value = ["PUBLIC", "PRIVATE", "UNLISTED"][privacy.min(2)].to_owned();
    if !save_to_online || !signed_in {
        let id = core.local.create(&title_value, &description_value);
        let root = root.clone();
        root.update(cx, |root, cx| {
            root.toast("Playlist created", cx);
            root.refresh_library(cx);
            root.open_playlist(id, title_value.clone(), None, false, cx);
        });
        return true;
    }

    let api = core.net.client().api();
    let title_for_task = title_value.clone();
    let description_for_task = description_value.clone();
    let privacy_for_task = privacy_value.clone();
    let handle = core.net.spawn(async move {
        let id = playlists::create_playlist(
            &api,
            &title_for_task,
            &description_for_task,
            &privacy_for_task,
        )
        .await?;
        playlists::await_playlist(&api, &id).await;
        Ok::<String, NetError>(id)
    });
    let root = root.clone();
    cx.spawn(async move |cx| {
        let result = handle.await;
        cx.update(|cx| match result {
            Ok(Ok(id)) => {
                root.update(cx, |root, cx| {
                    root.toast("Playlist created", cx);
                    root.refresh_library(cx);
                    root.open_playlist(id, title_value.clone(), None, false, cx);
                });
            }
            Ok(Err(err)) => {
                tracing::warn!(%err, "playlist creation failed");
                root.update(cx, |root, cx| {
                    root.toast("Could not create the playlist", cx)
                });
            }
            Err(_) => {
                root.update(cx, |root, cx| {
                    root.toast("Could not create the playlist", cx)
                });
            }
        });
    })
    .detach();
    true
}

// -- edit playlist -----------------------------------------------------------

struct EditTarget {
    id: String,
    title: String,
    description: String,
    privacy: String,
    cover_url: String,
    local: bool,
}

fn cover_url_for(core: &CoreRef, id: &str, title: &str) -> String {
    if is_local(id) {
        return core
            .local
            .playlist_items()
            .into_iter()
            .find(|item| item.id == id || item.title.trim() == title.trim())
            .and_then(|item| item.thumb)
            .unwrap_or_default();
    }
    if let Some(item) = core
        .net
        .caches()
        .library_playlists()
        .into_iter()
        .find(|item| item.id == id || item.title.trim() == title.trim())
    {
        return item.thumb.unwrap_or_default();
    }
    core.net
        .caches()
        .disk()
        .get(id)
        .and_then(|cached| cached.meta.thumbnails.last().cloned())
        .unwrap_or_default()
}

pub fn open_edit_playlist(
    core: CoreRef,
    root: Entity<AppRoot>,
    page: Entity<PlaylistPage>,
    window: &mut Window,
    cx: &mut App,
) {
    let (id, title, description, privacy) = {
        let page_ref = page.read(cx);
        (
            page_ref.playlist_id().to_owned(),
            page_ref.title().trim().to_owned(),
            page_ref.description().to_owned(),
            page_ref.privacy().map(|value| value.to_ascii_uppercase()),
        )
    };
    if id.is_empty() {
        root.update(cx, |root, cx| root.toast("Could not find the playlist", cx));
        return;
    }
    let cover_url = cover_url_for(&core, &id, &title);
    let target = EditTarget {
        local: is_local(&id),
        id,
        title,
        description,
        privacy: privacy.unwrap_or_else(|| "PUBLIC".to_owned()),
        cover_url,
    };
    let title_input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("Title")
            .default_value(target.title.clone())
    });
    let desc_input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("Description")
            .default_value(target.description.clone())
    });
    let privacy_index = match target.privacy.to_ascii_uppercase().as_str() {
        "PRIVATE" => 1,
        "UNLISTED" => 2,
        _ => 0,
    };
    let (cover_tx, cover_rx) = async_channel::unbounded::<PathBuf>();
    let form = cx.new(|cx| {
        EditForm::new(
            core.clone(),
            root.clone(),
            page.clone(),
            title_input.clone(),
            desc_input.clone(),
            target,
            privacy_index,
            cover_tx,
            cover_rx,
            cx,
        )
    });
    let form_for_dialog = form.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let child = form_for_dialog.clone();
        let on_ok_form = form_for_dialog.clone();
        dialog
            .title("Edit Playlist")
            .w(px(460.0))
            .child(child)
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label("Cancel")))
                    .child(
                        DialogAction::new()
                            .child(Button::new("edit-playlist-save").label("Save").primary()),
                    ),
            )
            .on_cancel(|_, _, _| true)
            .on_ok(move |_, _window, cx| save_edit(&on_ok_form, cx))
            .overlay_closable(true)
    });
}

struct EditForm {
    core: CoreRef,
    root: Entity<AppRoot>,
    page: Entity<PlaylistPage>,
    title: Entity<InputState>,
    description: Entity<InputState>,
    privacy: usize,
    target_id: String,
    local: bool,
    old_title: String,
    old_description: String,
    old_privacy: String,
    cover_url: String,
    selected_cover: Option<PathBuf>,
    cover_tx: async_channel::Sender<PathBuf>,
}

impl EditForm {
    #[allow(clippy::too_many_arguments)]
    fn new(
        core: CoreRef,
        root: Entity<AppRoot>,
        page: Entity<PlaylistPage>,
        title: Entity<InputState>,
        description: Entity<InputState>,
        target: EditTarget,
        privacy: usize,
        cover_tx: async_channel::Sender<PathBuf>,
        cover_rx: async_channel::Receiver<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.spawn(async move |this, cx| {
            while let Ok(path) = cover_rx.recv().await {
                if this
                    .update(cx, |form, cx| {
                        form.selected_cover = Some(path);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            core,
            root,
            page,
            title,
            description,
            privacy,
            target_id: target.id,
            local: target.local,
            old_title: target.title,
            old_description: target.description,
            old_privacy: target.privacy.to_ascii_uppercase(),
            cover_url: target.cover_url,
            selected_cover: None,
            cover_tx,
        }
    }
}

impl Render for EditForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme_for(cx);
        let cover_status = self
            .selected_cover
            .as_ref()
            .and_then(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "No file selected".to_owned());

        let public = Radio::new("edit-privacy-public")
            .label("Public")
            .checked(self.privacy == 0)
            .on_click(cx.listener(|this, _: &bool, _, cx| {
                this.privacy = 0;
                cx.notify();
            }));
        let private = Radio::new("edit-privacy-private")
            .label("Private")
            .checked(self.privacy == 1)
            .on_click(cx.listener(|this, _: &bool, _, cx| {
                this.privacy = 1;
                cx.notify();
            }));
        let unlisted = Radio::new("edit-privacy-unlisted")
            .label("Unlisted")
            .checked(self.privacy == 2)
            .on_click(cx.listener(|this, _: &bool, _, cx| {
                this.privacy = 2;
                cx.notify();
            }));

        let choose = Button::new("edit-playlist-choose-cover")
            .label("Choose File...")
            .icon(IconName::Image)
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                let receiver = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some("Choose Cover".into()),
                });
                let window_handle = window.window_handle();
                let cover_tx = this.cover_tx.clone();
                cx.spawn(async move |_this, cx| {
                    let picked = match receiver.await {
                        Ok(Ok(Some(mut paths))) => paths.pop(),
                        _ => None,
                    };
                    let Some(path) = picked else {
                        return;
                    };
                    let _ = window_handle.update(cx, |_, window, cx| {
                        let cover_tx = cover_tx.clone();
                        open_crop(path, window, cx, move |cropped| {
                            let _ = cover_tx.try_send(cropped);
                        });
                    });
                })
                .detach();
            }));

        div()
            .v_flex()
            .gap_3()
            .w_full()
            .child(field_label("Title", &theme))
            .child(Input::new(&self.title).id("edit-playlist-title").w_full())
            .child(field_label("Description", &theme))
            .child(
                Input::new(&self.description)
                    .id("edit-playlist-description")
                    .w_full(),
            )
            .child(field_label("Visibility", &theme))
            .child(
                div()
                    .h_flex()
                    .gap_4()
                    .items_center()
                    .child(public)
                    .child(private)
                    .child(unlisted),
            )
            .child(field_label("Playlist Cover", &theme))
            .child(
                div()
                    .h_flex()
                    .gap_3()
                    .items_center()
                    .w_full()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.0))
                            .text_color(theme.dim_fg)
                            .truncate()
                            .child(cover_status),
                    )
                    .child(choose),
            )
    }
}

fn save_edit(form: &Entity<EditForm>, cx: &mut App) -> bool {
    let (
        core,
        root,
        page,
        id,
        local,
        old_title,
        old_description,
        old_privacy,
        old_cover_url,
        new_title,
        new_description,
        new_privacy,
        cover_path,
    ) = {
        let form_ref = form.read(cx);
        let title = form_ref.title.read(cx).value().trim().to_string();
        let description = form_ref.description.read(cx).value().trim().to_string();
        let privacy = ["PUBLIC", "PRIVATE", "UNLISTED"][form_ref.privacy.min(2)].to_owned();
        (
            form_ref.core.clone(),
            form_ref.root.clone(),
            form_ref.page.clone(),
            form_ref.target_id.clone(),
            form_ref.local,
            form_ref.old_title.clone(),
            form_ref.old_description.clone(),
            form_ref.old_privacy.clone(),
            form_ref.cover_url.clone(),
            title,
            description,
            privacy,
            form_ref.selected_cover.clone(),
        )
    };
    if id.is_empty() {
        root.update(cx, |root, cx| root.toast("Could not find the playlist", cx));
        return true;
    }
    if new_title.is_empty() {
        return false;
    }
    let cover_title = if new_title.is_empty() {
        old_title.as_str()
    } else {
        new_title.as_str()
    };

    if local {
        let title_change = (new_title != old_title.trim()).then_some(new_title.as_str());
        let description_change =
            (new_description != old_description.trim()).then_some(new_description.as_str());
        core.local.edit(&id, title_change, description_change);
        if let (Some(source), Some(destination)) = (
            cover_path.as_ref(),
            core.paths.playlist_cover_path(cover_title),
        ) {
            if let Some(dir) = destination.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            match std::fs::copy(source, &destination) {
                Ok(_) => forget_texture(&destination.to_string_lossy()),
                Err(err) => tracing::warn!(%err, "local cover copy failed"),
            }
        }
        let page = page.clone();
        root.update(cx, |root, cx| {
            root.refresh_library(cx);
            root.toast("Playlist updated", cx);
        });
        page.update(cx, |page, cx| page.reload(cx));
        return true;
    }

    let changed = new_title != old_title.trim()
        || new_description != old_description.trim()
        || new_privacy != old_privacy;
    let destination = core.paths.playlist_cover_path(cover_title);
    let had_cover = cover_path.is_some();
    let api = core.net.client().api();
    let http = core.net.client().http().clone();
    let headers = core.net.client().browser_headers();
    let pid = id.clone();
    let old_title_task = old_title.trim().to_owned();
    let old_description_task = old_description.trim().to_owned();
    let old_privacy_task = old_privacy.to_ascii_uppercase();
    let new_title_task = new_title.clone();
    let new_description_task = new_description.clone();
    let new_privacy_task = new_privacy.clone();
    let destination_task = destination.clone();
    let old_cover_task = old_cover_url.clone();
    let handle = core.net.spawn(async move {
        let mut result: Result<(), NetError> = Ok(());
        if changed {
            let title_arg = (new_title_task != old_title_task).then_some(new_title_task.as_str());
            let description_arg = (new_description_task != old_description_task)
                .then_some(new_description_task.as_str());
            let privacy_arg =
                (new_privacy_task != old_privacy_task).then_some(new_privacy_task.as_str());
            result =
                playlists::edit_playlist(&api, &pid, title_arg, description_arg, privacy_arg).await;
        }
        if let Some(source) = cover_path {
            match headers.as_ref() {
                Some(headers) => {
                    match playlists::set_playlist_thumbnail(&api, &http, headers, &pid, &source)
                        .await
                    {
                        Ok(()) => tracing::info!(playlist_id = %pid, "playlist cover uploaded"),
                        Err(err) => tracing::warn!(%err, "playlist cover upload failed"),
                    }
                }
                None => tracing::warn!("no session for the cover upload"),
            }
            if let Some(destination) = destination_task {
                if let Some(dir) = destination.parent() {
                    let _ = tokio::fs::create_dir_all(dir).await;
                }
                match tokio::fs::copy(&source, &destination).await {
                    Ok(_) => crate::net::covers::mark_mirror(&destination, &old_cover_task).await,
                    Err(err) => tracing::warn!(%err, "local cover mirror failed"),
                }
            }
        }
        result
    });
    let core_for_task = core.clone();
    let id_for_task = id.clone();
    cx.spawn(async move |cx| {
        let result = handle.await;
        cx.update(|cx| {
            if had_cover {
                if let Some(destination) = destination.as_ref() {
                    forget_texture(&destination.to_string_lossy());
                }
            }
            core_for_task.net.caches().drop_cached_tracks(&id_for_task);
            match result {
                Ok(Ok(())) => {
                    root.update(cx, |root, cx| {
                        if had_cover {
                            root.refresh_library_card(&id_for_task, cx);
                        }
                        root.refresh_library(cx);
                        root.toast("Playlist updated", cx);
                    });
                }
                Ok(Err(err)) => {
                    tracing::warn!(%err, "edit playlist failed");
                    root.update(cx, |root, cx| {
                        root.toast("Could not update the playlist", cx)
                    });
                }
                Err(_) => {
                    root.update(cx, |root, cx| {
                        root.toast("Could not update the playlist", cx)
                    });
                }
            }
            page.update(cx, |page, cx| page.reload(cx));
        });
    })
    .detach();
    true
}

// -- cover crop --------------------------------------------------------------

static CROP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn crop_temp_path() -> PathBuf {
    std::env::temp_dir().join(format!(
        "polaris_player_crop_{}_{}.png",
        std::process::id(),
        CROP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ))
}

fn crop_center_square(source: &Path, destination: &Path) -> Result<(), String> {
    let image = image::open(source).map_err(|err| err.to_string())?;
    let (width, height) = (image.width(), image.height());
    let side = width.min(height);
    if side == 0 {
        return Err("empty image".to_owned());
    }
    let x = (width - side) / 2;
    let y = (height - side) / 2;
    let cropped = image.crop_imm(x, y, side, side).resize_exact(
        512,
        512,
        image::imageops::FilterType::Lanczos3,
    );
    cropped.save(destination).map_err(|err| err.to_string())
}

pub fn open_crop(
    image_path: PathBuf,
    window: &mut Window,
    cx: &mut App,
    on_done: impl Fn(PathBuf) + 'static,
) {
    let callback: Rc<RefCell<Option<Box<dyn Fn(PathBuf)>>>> =
        Rc::new(RefCell::new(Some(Box::new(on_done))));
    let preview_path = image_path;
    window.open_dialog(cx, move |dialog: Dialog, _, cx: &mut App| {
        let theme = theme(cx);
        let img_path = preview_path.clone();
        let source_path = preview_path.clone();
        let callback = callback.clone();
        dialog
            .title("Edit Playlist Cover")
            .w(px(420.0))
            .child(
                div()
                    .v_flex()
                    .items_center()
                    .gap_3()
                    .w_full()
                    .child(
                        div()
                            .size(px(320.0))
                            .rounded(px(12.0))
                            .overflow_hidden()
                            .bg(theme.card_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(img(img_path).size_full().object_fit(ObjectFit::Cover)),
                    )
                    .child(muted("Center square crop · 512 × 512 PNG", 12.0, &theme)),
            )
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label("Cancel")))
                    .child(
                        DialogAction::new().child(
                            Button::new("crop-cover-save")
                                .label("Save & Use PNG")
                                .primary(),
                        ),
                    ),
            )
            .on_ok(move |_, _, cx| {
                let source = source_path.clone();
                let callback = callback.clone();
                let output = crop_temp_path();
                let destination = output.clone();
                let task = cx
                    .background_executor()
                    .spawn(async move { crop_center_square(&source, &destination) });
                cx.spawn(async move |_cx| match task.await {
                    Ok(()) => {
                        if let Some(callback) = callback.borrow_mut().take() {
                            callback(output);
                        }
                    }
                    Err(err) => tracing::warn!(?err, "cover crop failed"),
                })
                .detach();
                true
            })
            .on_cancel(|_, _, _| true)
            .overlay_closable(true)
    });
}
