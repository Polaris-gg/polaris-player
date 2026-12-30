//! GPUI discography page: an artist's albums, singles, videos or songs as a
//! wrapped card grid with title/artist filtering and a load/refresh path.

use std::cell::{Cell, RefCell};

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::{h_flex, v_flex, StyledExt as _};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::CoreRef;
use crate::model::{ItemKind, MediaItem, Track};
use crate::queue::QueueSource;
use crate::ui::components::{muted, pill_button, spinner, status_block};
use crate::ui::cover::cover_art;
use crate::ui::pages::artist::{activate_item, item_menu};
use crate::ui::root::AppRoot;
use crate::ui::theme::AppTheme;

const CARD_SIZE: f32 = 150.0;

pub struct DiscographyPage {
    core: CoreRef,
    root: Entity<AppRoot>,
    channel_id: String,
    title: String,
    browse_id: Option<String>,
    params: Option<String>,
    items: RefCell<Vec<MediaItem>>,
    filter: RefCell<String>,
    loading: Cell<bool>,
    error: RefCell<Option<String>>,
    generation: Cell<u64>,
    has_more: Cell<bool>,
}

impl DiscographyPage {
    pub fn new(
        core: CoreRef,
        root: Entity<AppRoot>,
        channel_id: String,
        title: String,
        browse_id: Option<String>,
        params: Option<String>,
        initial: Vec<MediaItem>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = Self {
            core,
            root,
            channel_id,
            title,
            browse_id,
            params,
            items: RefCell::new(initial),
            filter: RefCell::new(String::new()),
            loading: Cell::new(false),
            error: RefCell::new(None),
            generation: Cell::new(0),
            has_more: Cell::new(true),
        };
        page.refresh(cx);
        page
    }

    pub fn set_filter(&mut self, text: &str, cx: &mut Context<Self>) {
        *self.filter.borrow_mut() = text.to_owned();
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        self.loading.set(true);
        self.error.replace(None);
        self.has_more.set(true);
        cx.notify();
        let api = self.core.net.client().api();
        let http = self.core.net.client().http().clone();
        let channel_id = self.channel_id.clone();
        let title = self.title.clone();
        let browse_id = self.browse_id.clone();
        let params = self.params.clone();
        let handle = self.core.net.spawn(async move {
            let result: Result<Vec<MediaItem>, crate::net::ytmusic::NetError> = match (browse_id, params) {
                (Some(browse), Some(section_params)) => {
                    let first = crate::net::playlists::artist_albums(
                        &api,
                        &browse,
                        Some(&section_params),
                        None,
                    )
                    .await
                    .unwrap_or_default();
                    if first.is_empty() {
                        let section = title.rsplit(" - ").next().unwrap_or(&title);
                        crate::net::playlists::channel_grid_as_visitor(&http, &browse, section).await
                    } else {
                        Ok(first)
                    }
                }
                (Some(browse), None) => {
                    match crate::net::playlists::get_playlist(&api, &browse, None).await {
                        Ok(details) => Ok(details.tracks.into_iter().map(track_item).collect()),
                        Err(_) => {
                            crate::net::playlists::raw_parse_channel_content(&api, &browse, None).await
                        }
                    }
                }
                (None, section_params) => {
                    if channel_id.is_empty() {
                        Ok(Vec::new())
                    } else {
                        match section_params {
                            Some(section_params) => {
                                crate::net::playlists::artist_albums(
                                    &api,
                                    &channel_id,
                                    Some(&section_params),
                                    None,
                                )
                                .await
                            }
                            None => {
                                crate::net::playlists::raw_parse_channel_content(
                                    &api,
                                    &channel_id,
                                    None,
                                )
                                .await
                            }
                        }
                    }
                }
            };
            result.map(|mut items| {
                crate::net::artist::newest_first(&mut items);
                items
            })
        });
        cx.spawn(async move |this, cx| {
            let outcome = handle.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation.get() != generation {
                    return;
                }
                this.loading.set(false);
                match outcome {
                    Ok(Ok(items)) => {
                        let has_existing = !this.items.borrow().is_empty();
                        if !items.is_empty() || !has_existing {
                            *this.items.borrow_mut() = items;
                        }
                        this.has_more.set(false);
                        this.error.replace(None);
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(%err, "discography load failed");
                        this.has_more.set(false);
                        if this.items.borrow().is_empty() {
                            this.error.replace(Some(err.to_string()));
                        }
                    }
                    Err(err) => {
                        tracing::warn!(%err, "discography task failed");
                        this.has_more.set(false);
                        if this.items.borrow().is_empty() {
                            this.error.replace(Some(err.to_string()));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_card(
        &self,
        item: &MediaItem,
        index: usize,
        source: Option<QueueSource>,
        theme: &AppTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = item.shown_title();
        let detail = item.detail();
        let cover = cover_art(
            &self.core.cover,
            item.thumb.as_deref().unwrap_or(""),
            &item.id,
            CARD_SIZE,
            8.0,
            theme.card_bg,
            theme.dim_fg,
        );
        let click_item = item.clone();
        let click_source = source.clone();
        let menu_item = item.clone();
        let menu_source = source;
        let menu_core = self.core.clone();
        let menu_root = self.root.clone();
        let hover = theme.hover;
        let card = div()
            .id(format!("discography-card-{index}-{}", item.id))
            .w(px(CARD_SIZE))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(4.0))
            .rounded(px(10.0))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let item = click_item.clone();
                let source = click_source.clone();
                activate_item(&this.core, &this.root, &item, source, cx);
            }))
            .child(cover)
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg)
                    .child(title),
            )
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(theme.dim_fg)
                    .child(detail),
            );
        card.context_menu(move |menu, _window, _cx| {
            item_menu(
                menu,
                menu_core.clone(),
                menu_root.clone(),
                menu_item.clone(),
                menu_source.clone(),
            )
        })
        .into_any_element()
    }
}

impl Render for DiscographyPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = crate::ui::theme::theme_for(cx);
        let query = self.filter.borrow().trim().to_lowercase();
        let total = self.items.borrow().len();
        let items: Vec<MediaItem> = {
            let all = self.items.borrow();
            if query.is_empty() {
                all.clone()
            } else {
                all.iter()
                    .filter(|item| {
                        item.title.to_lowercase().contains(&query)
                            || item.artists_text().to_lowercase().contains(&query)
                    })
                    .cloned()
                    .collect()
            }
        };
        let loading = self.loading.get();
        let error = self.error.borrow().clone();
        let mut content = v_flex().w_full().gap(px(18.0));
        let mut heading = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(24.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.fg)
                    .child(self.title.clone()),
            );
        if total > 0 {
            heading = heading.child(
                div()
                    .flex_none()
                    .text_size(px(13.0))
                    .text_color(theme.dim_fg)
                    .child(trn!("{n} item", "{n} items", total)),
            );
        }
        content = content.child(heading);
        let body: AnyElement = if total == 0 {
            if loading {
                div()
                    .w_full()
                    .h(px(360.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        v_flex()
                            .items_center()
                            .gap(px(12.0))
                            .child(spinner(&theme))
                            .child(muted(tr!("Loading releases…"), 13.0, &theme)),
                    )
                    .into_any_element()
            } else if let Some(error) = error {
                let retry = pill_button(
                    "discography-retry",
                    tr!("Retry"),
                    Some(IconName::RefreshCw),
                    &theme,
                    cx.listener(|this, _: &ClickEvent, _, cx| this.refresh(cx)),
                )
                .into_any_element();
                div()
                    .w_full()
                    .child(status_block(
                        IconName::TriangleAlert,
                        tr!("Couldn't load this list"),
                        error,
                        &theme,
                        Some(retry),
                    ))
                    .into_any_element()
            } else {
                div()
                    .w_full()
                    .child(status_block(
                        IconName::Search,
                        tr!("No results"),
                        tr!("Nothing was found in this section."),
                        &theme,
                        None,
                    ))
                    .into_any_element()
            }
        } else if items.is_empty() {
            div()
                .w_full()
                .child(status_block(
                    IconName::Search,
                    tr!("No matches"),
                    tr!("Nothing here matches your filter."),
                    &theme,
                    None,
                ))
                .into_any_element()
        } else {
            let source = QueueSource::shelf(&self.title);
            let mut grid = div()
                .id("discography-grid")
                .w_full()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap(px(12.0));
            for (index, item) in items.iter().enumerate() {
                grid = grid.child(self.render_card(item, index, source.clone(), &theme, cx));
            }
            let mut wrapper = v_flex().w_full().gap(px(16.0)).child(grid);
            if loading {
                wrapper = wrapper.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_center()
                        .gap(px(8.0))
                        .child(spinner(&theme))
                        .child(muted(tr!("Loading..."), 13.0, &theme)),
                );
            } else if self.has_more.get() {
                wrapper = wrapper.child(
                    h_flex().w_full().justify_center().child(pill_button(
                        "discography-load-more",
                        tr!("Load More"),
                        None,
                        &theme,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.refresh(cx)),
                    )),
                );
            }
            wrapper.into_any_element()
        };
        content = content.child(body);
        div()
            .id("discography-scroll")
            .size_full()
            .overflow_y_scroll()
            .bg(theme.view_bg)
            .child(
                div()
                    .w_full()
                    .max_w(px(1200.0))
                    .mx_auto()
                    .px(px(24.0))
                    .py(px(24.0))
                    .child(content),
            )
    }
}

fn track_item(track: Track) -> MediaItem {
    let Track {
        video_id,
        title,
        artists,
        album,
        thumb,
        duration_seconds,
        like_status,
        is_explicit,
        is_live,
        ..
    } = track;
    MediaItem {
        kind: ItemKind::Song,
        id: video_id.0,
        title,
        artists,
        album,
        thumb,
        duration_seconds,
        explicit: is_explicit,
        is_live,
        like_status: Some(like_status),
        ..MediaItem::default()
    }
}
