//! Explore tab: mood and genre pills, new release/video/trending strips,
//! charts with a country picker, and the search results view.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::CoreRef;
use crate::model::{ItemKind, MediaItem, Named, Person};
use crate::net::browse::Browse;
use crate::net::explore::{self, Category, ExploreData, Trend};
use crate::net::search::{self, SearchFilter, SearchResults};
use crate::state::PlayerEvent;
use crate::ui::components::{icon, muted, secondary_pill, spinner, status_block};
use crate::ui::cover::cover_art;
use crate::ui::pages::home::{
    activate_item, effective_like_status, item_context_menu, item_menu_button,
    like_button_el, list_row, media_card, playable_pool, toggle_like,
};
use crate::ui::root::AppRoot;
use crate::ui::theme::{theme_for, AppTheme};

const PILL_LIMIT: usize = 20;
const NEW_RELEASE_LIMIT: usize = 10;
const VIDEO_LIMIT: usize = 5;
const TRENDING_LIMIT: usize = 5;
const CHART_ARTIST_LIMIT: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SearchTab {
    Main,
    Songs,
    Artists,
    Playlists,
    Other,
}

impl SearchTab {
    fn key(self) -> &'static str {
        match self {
            SearchTab::Main => "main",
            SearchTab::Songs => "songs",
            SearchTab::Artists => "artists",
            SearchTab::Playlists => "playlists",
            SearchTab::Other => "other",
        }
    }
}

pub struct ExplorePage {
    core: CoreRef,
    root: Entity<AppRoot>,
    data: Option<ExploreData>,
    explore_loading: bool,
    explore_loaded: bool,
    explore_error: Option<String>,
    explore_retry: u32,
    explore_gen: u64,
    charts_country: String,
    current_query: Option<String>,
    search_loading: bool,
    search_results: Option<SearchResults>,
    search_tab: SearchTab,
    search_gen: u64,
    more_loading: Option<SearchFilter>,
    _subs: Vec<Subscription>,
}

impl ExplorePage {
    pub fn new(core: CoreRef, root: Entity<AppRoot>, cx: &mut Context<Self>) -> Self {
        let charts_country = core
            .paths
            .read_prefs()
            .get("charts_country")
            .and_then(|value| value.as_str())
            .unwrap_or("ZZ")
            .to_owned();
        let hub = core.hub.clone();
        let sub = cx.subscribe(&hub, |this: &mut Self, _hub, event: &PlayerEvent, cx| match event {
            PlayerEvent::Track | PlayerEvent::Queue | PlayerEvent::Status | PlayerEvent::QueueStarted | PlayerEvent::Auth => cx.notify(),
            _ => {}
        });
        let mut page = Self {
            core,
            root,
            data: None,
            explore_loading: false,
            explore_loaded: false,
            explore_error: None,
            explore_retry: 0,
            explore_gen: 0,
            charts_country,
            current_query: None,
            search_loading: false,
            search_results: None,
            search_tab: SearchTab::Main,
            search_gen: 0,
            more_loading: None,
            _subs: vec![sub],
        };
        page.load_explore_data(false, cx);
        page
    }

    pub fn show_explore(&mut self, cx: &mut Context<Self>) {
        self.search_gen = self.search_gen.wrapping_add(1);
        self.current_query = None;
        self.search_loading = false;
        self.search_results = None;
        self.more_loading = None;
        self.search_tab = SearchTab::Main;
        if !self.explore_loaded && !self.explore_loading {
            self.load_explore_data(false, cx);
        }
        cx.notify();
    }

    pub fn show_results(&mut self, query: &str, cx: &mut Context<Self>) {
        let query = query.trim();
        if query.is_empty() {
            self.show_explore(cx);
            return;
        }
        if self.current_query.as_deref() == Some(query) {
            return;
        }
        self.start_search(query.to_owned(), cx);
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(query) = self.current_query.clone() {
            self.current_query = None;
            self.start_search(query, cx);
        } else {
            self.load_explore_data(true, cx);
        }
    }

    fn start_search(&mut self, query: String, cx: &mut Context<Self>) {
        self.search_gen = self.search_gen.wrapping_add(1);
        let my_gen = self.search_gen;
        self.current_query = Some(query.clone());
        self.search_loading = true;
        self.search_results = None;
        self.more_loading = None;
        self.search_tab = SearchTab::Main;
        cx.notify();

        if !self.core.online.is_online() {
            let items = local_results(&self.core.downloads.all(), &query);
            self.search_results = Some(SearchResults { items, ..SearchResults::default() });
            self.search_loading = false;
            cx.notify();
            return;
        }

        let api: Arc<dyn Browse> = self.core.net.client().api();
        let query_c = query.clone();
        let handle = self.core.net.spawn(search::search_all(api, query_c));
        let root = self.root.clone();
        let wanted = query.clone();
        cx.spawn(async move |this, cx| {
            let outcome = handle.await;
            let toast: Option<String> = this
                .update(cx, |this, cx| {
                    if this.search_gen != my_gen || this.current_query.as_deref() != Some(wanted.as_str()) {
                        return None;
                    }
                    this.search_loading = false;
                    this.more_loading = None;
                    this.search_tab = SearchTab::Main;
                    match outcome {
                        Ok(Ok(results)) => {
                            this.search_results = Some(results);
                            cx.notify();
                            None
                        }
                        Ok(Err(err)) => {
                            tracing::warn!(%err, query = %wanted, "search failed");
                            this.search_results = Some(SearchResults::default());
                            cx.notify();
                            Some(tr!("Search failed: {err}", err = err))
                        }
                        Err(_) => {
                            this.search_results = Some(SearchResults::default());
                            cx.notify();
                            None
                        }
                    }
                })
                .ok()
                .flatten();
            if let Some(message) = toast {
                let _ = cx.update(|cx| {
                    root.update(cx, |root, cx| root.toast(message, cx));
                });
            }
        })
        .detach();
    }

    fn load_explore_data(&mut self, force: bool, cx: &mut Context<Self>) {
        if (self.explore_loading || self.explore_loaded) && !force {
            return;
        }
        self.explore_gen = self.explore_gen.wrapping_add(1);
        let my_gen = self.explore_gen;
        if force {
            self.explore_loaded = false;
        }
        self.explore_loading = true;
        self.explore_error = None;
        cx.notify();

        if !self.core.online.is_online() {
            self.explore_loading = false;
            self.explore_loaded = false;
            self.explore_error = Some("offline".to_owned());
            self.data = None;
            cx.notify();
            return;
        }

        let api: Arc<dyn Browse> = self.core.net.client().api();
        let labels: Option<Arc<dyn Browse>> = self.core.net.client().localized_api().map(|api| api as Arc<dyn Browse>);
        let country = self.charts_country.clone();
        let handle = self.core.net.spawn(explore::load_explore(api, labels, country));
        cx.spawn(async move |this, cx| {
            let outcome = handle.await;
            let retry = this
                .update(cx, |this, cx| {
                    if this.explore_gen != my_gen {
                        return None;
                    }
                    match outcome {
                        Ok(Ok(data)) => {
                            this.explore_loading = false;
                            this.explore_loaded = true;
                            this.explore_retry = 0;
                            this.explore_error = None;
                            this.data = Some(data);
                            cx.notify();
                            None
                        }
                        Ok(Err(err)) => {
                            tracing::warn!(%err, "explore fetch failed");
                            this.handle_explore_failure(cx)
                        }
                        Err(_) => {
                            this.explore_loading = false;
                            this.explore_loaded = false;
                            this.explore_error = Some("error".to_owned());
                            this.data = None;
                            cx.notify();
                            None
                        }
                    }
                })
                .ok()
                .flatten();
            if let Some(attempt) = retry {
                let timer = cx.background_executor().timer(Duration::from_millis(1500 * attempt as u64));
                timer.await;
                let _ = this.update(cx, |this, cx| {
                    this.load_explore_data(true, cx);
                });
            }
        })
        .detach();
    }

    fn handle_explore_failure(&mut self, cx: &mut Context<Self>) -> Option<u32> {
        if !self.core.online.is_online() {
            self.explore_loading = false;
            self.explore_loaded = false;
            self.explore_error = Some("offline".to_owned());
            self.data = None;
            cx.notify();
            return None;
        }
        if self.explore_retry < 3 {
            self.explore_retry += 1;
            self.explore_loading = true;
            self.explore_error = None;
            cx.notify();
            Some(self.explore_retry)
        } else {
            self.explore_loading = false;
            self.explore_loaded = false;
            self.explore_error = Some("error".to_owned());
            self.data = None;
            cx.notify();
            None
        }
    }

    fn retry_action(&self, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        secondary_pill(
            "explore-retry",
            Some(tr!("Retry")),
            Some(IconName::RefreshCw),
            theme,
            cx.listener(|this, _: &ClickEvent, _window, cx| {
                this.explore_retry = 0;
                this.load_explore_data(true, cx);
            }),
        )
        .into_any_element()
    }

    fn render_explore_feed(&self, data: &ExploreData, compact: bool, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        let gap = if compact { 16.0 } else { 24.0 };
        let mut content = div()
            .w_full()
            .max_w(px(1024.0))
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(gap))
            .px(px(12.0))
            .py(px(24.0));

        let with_podcasts = |pills: &[Category]| -> Vec<Category> {
            let mut out = Vec::with_capacity(pills.len() + 1);
            out.push(Category { title: tr!("Podcasts"), params: explore::PODCASTS_KEY.to_owned() });
            out.extend(pills.iter().cloned());
            out
        };

        if !data.for_you.is_empty() || !data.moods.is_empty() || !data.genres.is_empty() {
            let unpicked = |pills: Vec<Category>| -> Vec<Category> {
                pills
                    .into_iter()
                    .filter(|category| !data.for_you.iter().any(|lead| lead.title == category.title))
                    .collect()
            };
            let moods = unpicked(data.moods.clone());
            if !moods.is_empty() {
                content = content.child(self.pill_section(tr!("Moods & Moments"), &[], &moods, theme, cx, "explore-moods"));
            }
            let genres = unpicked(with_podcasts(&data.genres));
            if !data.for_you.is_empty() || !genres.is_empty() {
                let title = if data.for_you.is_empty() { tr!("Genres") } else { tr!("For You & Genres") };
                content = content.child(self.pill_section(title, &data.for_you, &genres, theme, cx, "explore-genres"));
            }
        } else {
            let pills = with_podcasts(&data.feed.moods_and_genres);
            if !pills.is_empty() {
                content = content.child(self.pill_section(tr!("Moods & Genres"), &[], &pills, theme, cx, "explore-moods-genres"));
            }
        }

        let releases = capped(&data.feed.new_releases, NEW_RELEASE_LIMIT);
        if !releases.is_empty() {
            content = content.child(self.feed_strip_section(tr!("New Albums & Singles"), releases, compact, theme, cx, "explore-releases"));
        }
        let videos = capped(&data.feed.new_videos, VIDEO_LIMIT);
        if !videos.is_empty() {
            content = content.child(self.feed_strip_section(tr!("New Music Videos"), videos, compact, theme, cx, "explore-videos"));
        }
        let trending = capped(&data.feed.trending, TRENDING_LIMIT);
        if !trending.is_empty() {
            content = content.child(self.feed_strip_section(tr!("Trending"), trending, compact, theme, cx, "explore-trending"));
        }
        if let Some(charts) = data.charts.as_ref() {
            content = content.child(self.charts_section(charts, compact, theme, cx));
        }

        div()
            .id("explore-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(div().w_full().flex().justify_center().child(content))
            .into_any_element()
    }

    fn pill_section(
        &self,
        title: String,
        lead: &[Category],
        categories: &[Category],
        theme: &AppTheme,
        cx: &mut Context<Self>,
        id_prefix: &str,
    ) -> AnyElement {
        let mut section = div().w_full().flex().flex_col().gap(px(8.0));
        let mut header = div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(18.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.fg)
                    .child(title.clone()),
            );
        if categories.len() > PILL_LIMIT {
            let items: Vec<Category> = lead.iter().chain(categories.iter()).cloned().collect();
            let title_c = title.clone();
            let accent = theme.accent_text;
            header = header.child(
                div()
                    .id(format!("{id_prefix}-view-all"))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .cursor_pointer()
                    .text_size(px(13.0))
                    .text_color(theme.dim_fg)
                    .hover(move |style| style.text_color(accent))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        let title = title_c.clone();
                        let items = items.clone();
                        this.root.update(cx, |root, cx| root.open_all_moods(title, items, cx));
                    }))
                    .child(tr!("View All"))
                    .child(icon(IconName::ChevronRight, 14.0, theme.dim_fg)),
            );
        }
        section = section.child(header);

        let mut row = div().flex().flex_row().items_center().gap(px(8.0)).pb(px(4.0));
        let mut pills: Vec<&Category> = lead.iter().collect();
        pills.extend(categories.iter().take(PILL_LIMIT));
        for (index, category) in pills.into_iter().enumerate() {
            if index == lead.len() && index > 0 {
                row = row.child(div().w(px(1.0)).h(px(20.0)).mx(px(4.0)).bg(theme.border));
            }
            let title_c = category.title.clone();
            let params_c = category.params.clone();
            let hover = theme.card_hover;
            let click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
                let title = title_c.clone();
                let params = params_c.clone();
                this.root.update(cx, |root, cx| root.open_category(title, params, cx));
            });
            row = row.child(
                div()
                    .id(format!("{id_prefix}-pill-{index}-{}", category.params))
                    .px(px(14.0))
                    .py(px(7.0))
                    .rounded_full()
                    .bg(theme.card_bg)
                    .cursor_pointer()
                    .text_size(px(13.0))
                    .text_color(theme.fg)
                    .hover(move |style| style.bg(hover))
                    .on_click(click)
                    .child(category.title.clone()),
            );
        }
        section = section.child(div().id(format!("{id_prefix}-pills")).w_full().overflow_x_scroll().child(row));
        section.into_any_element()
    }

    fn feed_strip_section(
        &self,
        title: String,
        items: &[MediaItem],
        compact: bool,
        theme: &AppTheme,
        cx: &mut Context<Self>,
        id_prefix: &str,
    ) -> AnyElement {
        let mut section = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(18.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.fg)
                    .child(title.clone()),
            );
        section = section.child(self.card_strip(items, &title, compact, theme, cx, id_prefix));
        section.into_any_element()
    }

    fn card_strip(
        &self,
        items: &[MediaItem],
        shelf: &str,
        compact: bool,
        theme: &AppTheme,
        cx: &mut Context<Self>,
        id_prefix: &str,
    ) -> AnyElement {
        let pool = playable_pool(items);
        let size = if compact { 130.0 } else { 150.0 };
        let spacing = if compact { 8.0 } else { 16.0 };
        let mut strip = div().id(format!("{id_prefix}-scroll")).w_full().overflow_x_scroll().child(
            div().flex().flex_row().gap(px(spacing)).pb(px(4.0)),
        );
        for (idx, item) in items.iter().enumerate() {
            let item_c = item.clone();
            let pool_c = pool.clone();
            let shelf_c = shelf.to_owned();
            let click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
                activate_item(&this.core, &this.root, &item_c, &pool_c, &shelf_c, cx);
                cx.notify();
            });
            let menu = item_context_menu(&self.core, &self.root, item, &pool, shelf, None, false);
            strip = strip.child(media_card(
                &self.core,
                item,
                size,
                2,
                theme,
                format!("{id_prefix}-card-{idx}-{}", item.id),
                click,
                menu,
            ));
        }
        strip.into_any_element()
    }

    fn charts_section(&self, charts: &explore::Charts, compact: bool, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        let mut section = div().w_full().flex().flex_col().gap(px(14.0));
        let options = explore::country_options(&charts.countries);
        let current_label = options
            .iter()
            .find(|(code, _)| *code == self.charts_country)
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| self.charts_country.clone());
        let mut header = div()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .text_size(px(22.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.fg)
                    .child(tr!("Charts")),
            );
        if !options.is_empty() {
            let page = cx.entity();
            let options_for_menu = options.clone();
            let current_code = self.charts_country.clone();
            let menu_builder = move |mut menu: PopupMenu, _window: &mut Window, _cx: &mut Context<PopupMenu>| -> PopupMenu {
                let page = page.clone();
                let current = current_code.clone();
                for (code, name) in options_for_menu.clone() {
                    let checked = code == current;
                    let page = page.clone();
                    let code_c = code.clone();
                    menu = menu.item(
                        PopupMenuItem::new(name)
                            .checked(checked)
                            .on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                                let code_c = code_c.clone();
                                page.update(cx, |this, cx| {
                                    if this.charts_country == code_c {
                                        return;
                                    }
                                    this.charts_country = code_c.clone();
                                    let pref = code_c.clone();
                                    this.core.paths.update_prefs(|prefs| {
                                        prefs.insert("charts_country".to_owned(), serde_json::Value::String(pref));
                                    });
                                    this.load_explore_data(true, cx);
                                });
                            }),
                    );
                }
                menu
            };
            header = header.child(
                Button::new("charts-country")
                    .ghost()
                    .label(current_label)
                    .icon(icon(IconName::ChevronDown, 14.0, theme.fg))
                    .dropdown_menu(menu_builder),
            );
        }
        section = section.child(header);

        let mut body = div().w_full().flex().flex_col().gap(px(14.0));
        for (key, title, items) in [
            ("chart-videos", tr!("Trending"), &charts.videos),
            ("chart-daily", tr!("Daily"), &charts.daily),
            ("chart-weekly", tr!("Weekly"), &charts.weekly),
            ("chart-genres", tr!("Genre Charts"), &charts.genres),
        ] {
            if !items.is_empty() {
                body = body.child(self.chart_strip(key, title, items, compact, theme, cx));
            }
        }
        if !charts.artists.is_empty() {
            body = body.child(self.chart_artists(&charts.artists, theme, cx));
        }
        section = section.child(body);
        section.into_any_element()
    }

    fn chart_strip(
        &self,
        id_prefix: &str,
        title: String,
        items: &[MediaItem],
        compact: bool,
        theme: &AppTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut section = div().w_full().flex().flex_col().gap(px(8.0)).child(
            div()
                .text_size(px(17.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .child(title.clone()),
        );
        section = section.child(self.card_strip(items, &title, compact, theme, cx, id_prefix));
        section.into_any_element()
    }

    fn chart_artists(&self, artists: &[explore::ChartArtist], theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        let mut section = div().w_full().flex().flex_col().gap(px(8.0)).child(
            div()
                .text_size(px(17.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .child(tr!("Top Artists")),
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
        for (idx, artist) in artists.iter().take(CHART_ARTIST_LIMIT).enumerate() {
            if idx > 0 {
                list = list.child(div().w_full().h(px(1.0)).bg(theme.border));
            }
            let item = artist.item.clone();
            let click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
                let id = Some(item.id.clone());
                let name = item.title.clone();
                this.root.update(cx, |root, cx| root.open_artist(id, name, cx));
            });
            let menu = item_context_menu(&self.core, &self.root, &artist.item, &[], "Top Artists", None, false);
            let menu_button = if artist.item.id.is_empty() {
                None
            } else {
                Some(item_menu_button(
                    format!("chart-artist-menu-{idx}"),
                    &self.core,
                    &self.root,
                    &artist.item,
                    &[],
                    "Top Artists",
                    None,
                    false,
                    theme,
                ))
            };
            let (trend_icon, trend_color) = match artist.trend {
                Trend::Up => (IconName::TrendingUp, theme.success),
                Trend::Down => (IconName::TrendingDown, theme.danger),
                Trend::Neutral => (IconName::Minus, theme.dim_fg),
            };
            let hover = theme.hover;
            let mut row = div()
                .id(format!("chart-artist-{idx}-{}", artist.item.id))
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .px(px(12.0))
                .py(px(8.0))
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(click)
                .context_menu(menu)
                .child(
                    div()
                        .w(px(32.0))
                        .flex_none()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.dim_fg)
                        .child(artist.rank.clone().unwrap_or_default()),
                )
                .child(icon(trend_icon, 14.0, trend_color))
                .child(
                    div()
                        .size(px(44.0))
                        .flex_none()
                        .child(cover_art(
                            &self.core.cover,
                            artist.item.thumb.as_deref().unwrap_or(""),
                            "",
                            44.0,
                            22.0,
                            theme.card_bg,
                            theme.dim_fg,
                        )),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.fg)
                                .truncate()
                                .child(artist.item.title.clone()),
                        )
                        .when_some(
                            artist.item.subscribers.clone().filter(|subs| !subs.is_empty()),
                            |this, subs| {
                                this.child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(theme.dim_fg)
                                        .truncate()
                                        .child(subs),
                                )
                            },
                        ),
                );
            if let Some(button) = menu_button {
                row = row.child(button);
            }
            list = list.child(row);
        }
        section = section.child(list);
        section.into_any_element()
    }

    fn render_results(&self, query: &str, results: &SearchResults, compact: bool, theme: &AppTheme, cx: &mut Context<Self>) -> AnyElement {
        let mut all: Vec<MediaItem> = Vec::new();
        if let Some(top) = &results.top_result {
            all.push(top.clone());
        }
        all.extend(results.items.iter().cloned());
        if all.is_empty() {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(status_block(
                    IconName::Search,
                    tr!("No results"),
                    format!("Nothing found for \"{query}\""),
                    theme,
                    None,
                ))
                .into_any_element();
        }

        let songs: Vec<MediaItem> = all.iter().filter(|item| item.kind == ItemKind::Song).cloned().collect();
        let artists: Vec<MediaItem> = all.iter().filter(|item| item.kind == ItemKind::Artist).cloned().collect();
        let playlists: Vec<MediaItem> = all.iter().filter(|item| item.kind == ItemKind::Playlist).cloned().collect();
        let albums: Vec<MediaItem> = all.iter().filter(|item| item.kind == ItemKind::Album).cloned().collect();
        let videos_all: Vec<MediaItem> = all.iter().filter(|item| item.kind == ItemKind::Video).cloned().collect();
        let (episodes, videos): (Vec<MediaItem>, Vec<MediaItem>) = videos_all
            .into_iter()
            .partition(|item| item.item_type.as_deref() == Some("Episode"));

        let mut tabs: Vec<(SearchTab, String)> = vec![(SearchTab::Main, tr!("Main"))];
        if !songs.is_empty() {
            tabs.push((SearchTab::Songs, tr!("Songs")));
        }
        if !artists.is_empty() {
            tabs.push((SearchTab::Artists, tr!("Artists")));
        }
        if !playlists.is_empty() {
            tabs.push((SearchTab::Playlists, if compact { tr!("Playlists") } else { tr!("Community Playlists") }));
        }
        if !albums.is_empty() || !videos.is_empty() || !episodes.is_empty() {
            tabs.push((SearchTab::Other, if compact { tr!("Other") } else { tr!("Other results") }));
        }

        let mut tabs_row = div().w_full().flex().flex_row().items_center().gap(px(8.0));
        for (tab, label) in tabs {
            let active = self.search_tab == tab;
            let click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.search_tab = tab;
                cx.notify();
            });
            tabs_row = tabs_row.child(
                div()
                    .id(format!("search-tab-{}", tab.key()))
                    .px(px(14.0))
                    .py(px(7.0))
                    .rounded_full()
                    .cursor_pointer()
                    .text_size(px(13.0))
                    .bg(if active { theme.accent } else { theme.card_bg })
                    .text_color(if active { theme.accent_fg } else { theme.fg })
                    .on_click(click)
                    .child(label),
            );
        }

        let gap = if compact { 16.0 } else { 24.0 };
        let mut tab_content = div().w_full().flex().flex_col().gap(px(gap));
        let queue_title = search_queue_title(query);
        match self.search_tab {
            SearchTab::Main => {
                if let Some(top) = &results.top_result {
                    tab_content = tab_content.child(self.result_section(
                        tr!("Top Result"),
                        std::slice::from_ref(top),
                        &queue_title,
                        theme,
                        cx,
                        "search-top",
                    ));
                }
                if !results.items.is_empty() {
                    tab_content = tab_content.child(self.result_section(
                        tr!("Relevant Results"),
                        &results.items,
                        &queue_title,
                        theme,
                        cx,
                        "search-relevant",
                    ));
                }
            }
            SearchTab::Songs => {
                if !songs.is_empty() {
                    tab_content = tab_content.child(self.paged_section(
                        tr!("Songs"),
                        &songs,
                        query,
                        SearchFilter::Songs,
                        results.more_for(SearchFilter::Songs),
                        theme,
                        cx,
                        "search-songs",
                    ));
                }
            }
            SearchTab::Artists => {
                if !artists.is_empty() {
                    tab_content = tab_content.child(self.paged_section(
                        tr!("Artists"),
                        &artists,
                        query,
                        SearchFilter::Artists,
                        results.more_for(SearchFilter::Artists),
                        theme,
                        cx,
                        "search-artists",
                    ));
                }
            }
            SearchTab::Playlists => {
                if !playlists.is_empty() {
                    tab_content = tab_content.child(self.paged_section(
                        tr!("Playlists"),
                        &playlists,
                        query,
                        SearchFilter::CommunityPlaylists,
                        results.more_for(SearchFilter::CommunityPlaylists),
                        theme,
                        cx,
                        "search-playlists",
                    ));
                }
            }
            SearchTab::Other => {
                if !albums.is_empty() {
                    tab_content = tab_content.child(self.paged_section(
                        tr!("Albums"),
                        &albums,
                        query,
                        SearchFilter::Albums,
                        results.more_for(SearchFilter::Albums),
                        theme,
                        cx,
                        "search-albums",
                    ));
                }
                if !videos.is_empty() {
                    tab_content = tab_content.child(self.result_section(
                        tr!("Videos"),
                        &videos,
                        &queue_title,
                        theme,
                        cx,
                        "search-videos",
                    ));
                }
                if !episodes.is_empty() {
                    tab_content = tab_content.child(self.result_section(
                        tr!("More results"),
                        &episodes,
                        &queue_title,
                        theme,
                        cx,
                        "search-episodes",
                    ));
                }
            }
        }

        let content = div()
            .w_full()
            .max_w(px(1024.0))
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(gap))
            .px(px(12.0))
            .py(px(16.0))
            .child(tabs_row)
            .child(tab_content);
        div()
            .id("explore-results-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(div().w_full().flex().justify_center().child(content))
            .into_any_element()
    }

    fn result_section(
        &self,
        title: String,
        items: &[MediaItem],
        queue_title: &str,
        theme: &AppTheme,
        cx: &mut Context<Self>,
        id_prefix: &str,
    ) -> AnyElement {
        let section = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(18.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.fg)
                    .child(title),
            )
            .child(self.result_list(items, queue_title, theme, cx, id_prefix));
        section.into_any_element()
    }

    fn paged_section(
        &self,
        title: String,
        items: &[MediaItem],
        query: &str,
        filter: SearchFilter,
        more_token: Option<String>,
        theme: &AppTheme,
        cx: &mut Context<Self>,
        id_prefix: &str,
    ) -> AnyElement {
        let queue_title = search_queue_title(query);
        let mut section = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(18.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.fg)
                    .child(title),
            )
            .child(self.result_list(items, &queue_title, theme, cx, id_prefix));
        if let Some(token) = more_token {
            let loading = self.more_loading == Some(filter);
            let label = if loading { tr!("Loading…") } else { tr!("Show More") };
            let token_c = token.clone();
            let hover = theme.card_hover;
            let click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.load_more(filter, token_c.clone(), cx);
            });
            section = section.child(
                div().w_full().flex().justify_center().child(
                    div()
                        .id(format!("{id_prefix}-more"))
                        .px(px(18.0))
                        .py(px(8.0))
                        .rounded_full()
                        .bg(theme.card_bg)
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .text_color(theme.fg)
                        .hover(move |style| style.bg(hover))
                        .on_click(click)
                        .child(label),
                ),
            );
        }
        section.into_any_element()
    }

    fn result_list(
        &self,
        items: &[MediaItem],
        queue_title: &str,
        theme: &AppTheme,
        cx: &mut Context<Self>,
        id_prefix: &str,
    ) -> AnyElement {
        let pool = playable_pool(items);
        let mut list = div()
            .w_full()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.card_bg)
            .overflow_hidden()
            .flex()
            .flex_col();
        for (idx, item) in items.iter().enumerate() {
            if idx > 0 {
                list = list.child(div().w_full().h(px(1.0)).bg(theme.border));
            }
            let item_c = item.clone();
            let pool_c = pool.clone();
            let queue_c = queue_title.to_owned();
            let click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
                activate_item(&this.core, &this.root, &item_c, &pool_c, &queue_c, cx);
                cx.notify();
            });
            let menu = item_context_menu(&self.core, &self.root, item, &pool, queue_title, None, false);
            let playable = item.kind.is_playable();
            let subtitle = search_subtitle(item);
            let like = if playable {
                let status = effective_like_status(&self.core, item);
                let like_item = item.clone();
                let like_click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    toggle_like(&this.core, &like_item);
                    cx.notify();
                });
                Some(like_button_el(format!("{id_prefix}-like-{idx}"), status, theme, like_click))
            } else {
                None
            };
            let menu_button = if item.id.is_empty() {
                None
            } else {
                Some(item_menu_button(
                    format!("{id_prefix}-menu-{idx}"),
                    &self.core,
                    &self.root,
                    item,
                    &pool,
                    queue_title,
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
                playable,
                theme,
                format!("{id_prefix}-row-{idx}-{}", item.id),
                click,
                menu,
                like,
                menu_button,
            ));
        }
        list.into_any_element()
    }

    fn load_more(&mut self, filter: SearchFilter, token: String, cx: &mut Context<Self>) {
        if self.more_loading.is_some() {
            return;
        }
        let Some(query) = self.current_query.clone() else { return };
        self.more_loading = Some(filter);
        cx.notify();
        let my_gen = self.search_gen;
        let api: Arc<dyn Browse> = self.core.net.client().api();
        let query_c = query.clone();
        let handle = self.core.net.spawn(async move { search::search_more(&*api, &query_c, filter, &token).await });
        let root = self.root.clone();
        let wanted = query.clone();
        cx.spawn(async move |this, cx| {
            let outcome = handle.await;
            let toast: Option<String> = this
                .update(cx, |this, cx| {
                    if this.search_gen != my_gen || this.current_query.as_deref() != Some(wanted.as_str()) {
                        return None;
                    }
                    this.more_loading = None;
                    match outcome {
                        Ok(Ok(more)) => {
                            let next_token = more.more_for(filter);
                            let mut added = 0usize;
                            if let Some(data) = this.search_results.as_mut() {
                                for item in more.items {
                                    if !data.items.iter().any(|existing| existing.id == item.id) {
                                        data.items.push(item);
                                        added += 1;
                                    }
                                }
                                let next = next_token.filter(|_| added > 0);
                                data.more.retain(|(existing_filter, _)| *existing_filter != filter);
                                if let Some(token) = next {
                                    data.more.push((filter, token));
                                }
                            }
                            cx.notify();
                            None
                        }
                        Ok(Err(err)) => {
                            tracing::warn!(%err, "more search results failed");
                            cx.notify();
                            Some(tr!("Could not load more results"))
                        }
                        Err(_) => {
                            cx.notify();
                            None
                        }
                    }
                })
                .ok()
                .flatten();
            if let Some(message) = toast {
                let _ = cx.update(|cx| {
                    root.update(cx, |root, cx| root.toast(message, cx));
                });
            }
        })
        .detach();
    }
}

impl Render for ExplorePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme_for(cx);
        let compact = window.viewport_size().width < px(500.0);

        if self.current_query.is_some() {
            if self.search_loading {
                return div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(spinner(&theme))
                    .child(muted(tr!("Searching…"), 14.0, &theme))
                    .into_any_element();
            }
            if let (Some(query), Some(results)) = (self.current_query.as_deref(), self.search_results.as_ref()) {
                return self.render_results(query, results, compact, &theme, cx).into_any_element();
            }
            return div().size_full().into_any_element();
        }

        if self.explore_loading && self.data.is_none() {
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
        if let Some(error) = self.explore_error.as_deref() {
            let offline = error == "offline";
            let (leading, title, description) = if offline {
                (
                    IconName::WifiOff,
                    tr!("You're offline"),
                    tr!("Explore requires an internet connection.\nYour downloaded songs are still available."),
                )
            } else {
                (IconName::TriangleAlert, tr!("Couldn't load Explore"), tr!("Try refreshing in a moment."))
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
        if let Some(data) = self.data.as_ref() {
            return self.render_explore_feed(data, compact, &theme, cx).into_any_element();
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .child(spinner(&theme))
            .child(muted(tr!("Loading…"), 14.0, &theme))
            .into_any_element()
    }
}

fn capped(items: &[MediaItem], limit: usize) -> &[MediaItem] {
    &items[..items.len().min(limit)]
}

fn search_queue_title(query: &str) -> String {
    tr!("Search: {query}", query = query.trim())
}

fn search_subtitle(item: &MediaItem) -> String {
    let detail = match item.kind {
        ItemKind::Artist => item.subscribers.clone().unwrap_or_default(),
        ItemKind::Song | ItemKind::Video => {
            let mut text = item.artists_text();
            if let Some(album) = &item.album {
                if !album.name.is_empty() {
                    text = if text.is_empty() { album.name.clone() } else { format!("{text} • {}", album.name) };
                }
            }
            text
        }
        ItemKind::Album => item.artists_text(),
        ItemKind::Playlist => match (&item.count, &item.views) {
            (Some(count), _) if !count.is_empty() => tr!("{count} songs", count),
            (_, Some(views)) => views.clone(),
            _ => item.artists_text(),
        },
    };
    let kind = item.kind_word();
    if detail.is_empty() { kind } else { format!("{kind} • {detail}") }
}

fn local_results(downloads: &[crate::downloads::store::Entry], query: &str) -> Vec<MediaItem> {
    let needle = query.to_lowercase();
    downloads
        .iter()
        .filter(|entry| {
            [&entry.title, &entry.artist, &entry.album]
                .iter()
                .any(|field| field.to_lowercase().contains(&needle))
        })
        .map(|entry| MediaItem {
            kind: ItemKind::Song,
            id: entry.video_id.clone(),
            title: entry.title.clone(),
            artists: vec![Person {
                name: entry.artist.clone(),
                id: (!entry.artist_id.is_empty()).then(|| entry.artist_id.clone()),
            }],
            album: (!entry.album.is_empty()).then(|| Named {
                name: entry.album.clone(),
                id: (!entry.album_id.is_empty()).then(|| entry.album_id.clone()),
            }),
            thumb: (!entry.thumbnail_url.is_empty()).then(|| entry.thumbnail_url.clone()),
            duration_seconds: entry.duration_seconds,
            like_status: Some(entry.like_status),
            ..MediaItem::default()
        })
        .collect()
}
