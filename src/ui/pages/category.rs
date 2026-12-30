//! Category page: the carousels behind one mood or genre pill. Song shelves
//! become boxed lists that show five rows until View All opens the rest;
//! everything else becomes a horizontal card strip.

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::CoreRef;
use crate::model::MediaItem;
use crate::net::browse::Browse;
use crate::net::explore::{self, CategorySection};
use crate::state::PlayerEvent;
use crate::ui::components::{muted, secondary_pill, spinner, status_block};
use crate::ui::pages::home::{
    activate_item, effective_like_status, item_context_menu, item_menu_button, like_button_el,
    list_row, media_card, playable_pool, toggle_like,
};
use crate::ui::root::AppRoot;
use crate::ui::theme::{theme_for, AppTheme};

const SONG_PREVIEW: usize = 5;
const SONG_ALL: usize = 1000;

pub struct CategoryPage {
    core: CoreRef,
    root: Entity<AppRoot>,
    title: String,
    params: String,
    sections: Vec<CategorySection>,
    loading: bool,
    error: Option<String>,
    generation: u64,
    section_limits: HashMap<String, usize>,
    _subs: Vec<Subscription>,
}

impl CategoryPage {
    pub fn new(core: CoreRef, root: Entity<AppRoot>, title: String, params: String, cx: &mut Context<Self>) -> Self {
        let hub = core.hub.clone();
        let sub = cx.subscribe(&hub, |this: &mut Self, _hub, event: &PlayerEvent, cx| match event {
            PlayerEvent::Track | PlayerEvent::Queue | PlayerEvent::Status | PlayerEvent::QueueStarted | PlayerEvent::Auth => cx.notify(),
            _ => {}
        });
        let mut page = Self {
            core,
            root,
            title,
            params,
            sections: Vec::new(),
            loading: false,
            error: None,
            generation: 0,
            section_limits: HashMap::new(),
            _subs: vec![sub],
        };
        page.refresh(cx);
        page
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let my_gen = self.generation;
        self.loading = true;
        self.error = None;
        self.sections.clear();
        self.section_limits.clear();
        cx.notify();

        if !self.core.online.is_online() {
            self.loading = false;
            self.error = Some("offline".to_owned());
            cx.notify();
            return;
        }

        let api: Arc<dyn Browse> = self.core.net.client().api();
        let labels: Option<Arc<dyn Browse>> = self.core.net.client().localized_api().map(|api| api as Arc<dyn Browse>);
        let params = self.params.clone();
        let handle = self.core.net.spawn(async move {
            if params == explore::PODCASTS_KEY {
                return explore::get_podcasts_page(&*api).await;
            }
            match labels {
                Some(labels) => explore::get_localized_category_page(&*api, &*labels, &params).await,
                None => explore::get_category_page(&*api, &params).await,
            }
        });
        cx.spawn(async move |this, cx| {
            let outcome = handle.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != my_gen {
                    return;
                }
                this.loading = false;
                match outcome {
                    Ok(Ok(sections)) => {
                        this.sections = sections;
                        this.error = None;
                    }
                    Ok(Err(err)) => {
                        tracing::warn!(%err, "category page failed");
                        this.error = Some("error".to_owned());
                    }
                    Err(_) => {
                        this.error = Some("error".to_owned());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn retry_action(&self, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        secondary_pill(
            "category-retry",
            Some(tr!("Retry")),
            Some(IconName::RefreshCw),
            theme,
            cx.listener(|this, _: &ClickEvent, _window, cx| {
                this.refresh(cx);
            }),
        )
        .into_any_element()
    }

    fn render_content(&self, compact: bool, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        let gap = if compact { 16.0 } else { 32.0 };
        let side = if compact { 12.0 } else { 16.0 };
        let mut content = div()
            .w_full()
            .max_w(px(1024.0))
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(gap))
            .px(px(side))
            .py(px(24.0))
            .child(
                div()
                    .text_size(px(28.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.fg)
                    .child(self.title.clone()),
            );
        for (idx, section) in self.sections.iter().enumerate() {
            if section.items.is_empty() {
                continue;
            }
            let title = crate::i18n::translated(&section.title)
                .or_else(|| section.shown_title.clone())
                .unwrap_or_else(|| section.title.clone());
            if is_song_section(section) {
                content = content.child(self.song_section(idx, section, &title, compact, theme, cx));
            } else {
                content = content.child(self.carousel_section(idx, section, &title, compact, theme, cx));
            }
        }
        div()
            .id("category-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(div().w_full().flex().justify_center().child(content))
            .into_any_element()
    }

    fn song_section(
        &self,
        idx: usize,
        section: &CategorySection,
        title: &str,
        _compact: bool,
        theme: &AppTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = section.title.clone();
        let limit = self.section_limits.get(&key).copied().unwrap_or(SONG_PREVIEW);
        let showing: Vec<MediaItem> = section.items.iter().take(limit).cloned().collect();
        let pool = playable_pool(&showing);
        let mut section_box = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(18.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.fg)
                    .child(title.to_owned()),
            );
        let mut list = div()
            .w_full()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.card_bg)
            .overflow_hidden()
            .flex()
            .flex_col();
        for (row_idx, item) in showing.iter().enumerate() {
            if row_idx > 0 {
                list = list.child(div().w_full().h(px(1.0)).bg(theme.border));
            }
            let item_c = item.clone();
            let pool_c = pool.clone();
            let shelf_c = title.to_owned();
            let click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
                activate_item(&this.core, &this.root, &item_c, &pool_c, &shelf_c, cx);
                cx.notify();
            });
            let menu = item_context_menu(&self.core, &self.root, item, &pool, title, None, false);
            let subtitle = plain_subtitle(item);
            let playable = item.kind.is_playable();
            let like = if playable {
                let status = effective_like_status(&self.core, item);
                let like_item = item.clone();
                let like_click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    toggle_like(&this.core, &like_item);
                    cx.notify();
                });
                Some(like_button_el(format!("category-like-{idx}-{row_idx}"), status, theme, like_click))
            } else {
                None
            };
            let menu_button = if item.id.is_empty() {
                None
            } else {
                Some(item_menu_button(
                    format!("category-menu-{idx}-{row_idx}"),
                    &self.core,
                    &self.root,
                    item,
                    &pool,
                    title,
                    None,
                    false,
                    theme,
                ))
            };
            list = list.child(list_row(
                &self.core,
                item,
                &subtitle,
                false,
                false,
                theme,
                format!("category-row-{idx}-{row_idx}-{}", item.id),
                click,
                menu,
                like,
                menu_button,
            ));
        }
        section_box = section_box.child(list);
        if section.items.len() > limit {
            let key_c = key.clone();
            let click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.section_limits.insert(key_c.clone(), SONG_ALL);
                cx.notify();
            });
            section_box = section_box.child(
                div().w_full().flex().justify_center().child(secondary_pill(
                    format!("category-view-all-{idx}"),
                    Some(tr!("View All")),
                    None,
                    theme,
                    click,
                )),
            );
        }
        section_box.into_any_element()
    }

    fn carousel_section(
        &self,
        idx: usize,
        section: &CategorySection,
        title: &str,
        compact: bool,
        theme: &AppTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pool = playable_pool(&section.items);
        let size = if compact { 130.0 } else { 150.0 };
        let spacing = if compact { 8.0 } else { 16.0 };
        let mut strip = div().id(format!("category-strip-{idx}")).w_full().overflow_x_scroll().child(
            div().flex().flex_row().gap(px(spacing)).pb(px(4.0)),
        );
        for (card_idx, item) in section.items.iter().enumerate() {
            let item_c = item.clone();
            let pool_c = pool.clone();
            let shelf_c = title.to_owned();
            let click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
                activate_item(&this.core, &this.root, &item_c, &pool_c, &shelf_c, cx);
                cx.notify();
            });
            let menu = item_context_menu(&self.core, &self.root, item, &pool, title, None, true);
            strip = strip.child(media_card(
                &self.core,
                item,
                size,
                1,
                theme,
                format!("category-card-{idx}-{card_idx}-{}", item.id),
                click,
                menu,
            ));
        }
        let mut section_box = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .text_size(px(18.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.fg)
                    .child(title.to_owned()),
            );
        section_box = section_box.child(strip);
        section_box.into_any_element()
    }
}

impl Render for CategoryPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme_for(cx);
        let compact = window.viewport_size().width < px(500.0);
        if self.loading && self.sections.is_empty() {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .child(spinner(&theme))
                .child(muted(tr!("Loading…"), 14.0, &theme))
                .into_any_element();
        }
        if let Some(error) = self.error.as_deref() {
            let offline = error == "offline";
            let (leading, title, description) = if offline {
                (
                    IconName::WifiOff,
                    tr!("You're offline"),
                    tr!("Category pages need an internet connection.\nYour downloaded songs are still available."),
                )
            } else {
                (IconName::TriangleAlert, tr!("Couldn't load this page"), tr!("Try refreshing in a moment."))
            };
            let action = (!offline).then(|| self.retry_action(&theme, cx));
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(status_block(leading, title, description, &theme, action))
                .into_any_element();
        }
        self.render_content(compact, &theme, cx).into_any_element()
    }
}

fn is_song_section(section: &CategorySection) -> bool {
    if section.items.is_empty() {
        return false;
    }
    let title = section.title.to_lowercase();
    if title == "songs" {
        return true;
    }
    !title.contains("video") && section.items.iter().take(3).all(|item| item.kind.is_playable())
}

fn plain_subtitle(item: &MediaItem) -> String {
    if item.item_type.as_deref() != Some("Episode") {
        return item.artists_text();
    }
    let show = item.album.as_ref().map(|album| album.name.clone()).unwrap_or_else(|| item.artists_text());
    [show, item.duration_text().unwrap_or_default()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" \u{2022} ")
}
