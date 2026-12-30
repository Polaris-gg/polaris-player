//! All moods and genres page: every pill of one category row as a filtered
//! list of rows, each opening the category page.

use gpui_kit::assets::IconName;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::CoreRef;
use crate::net::explore::Category;
use crate::ui::components::{icon, muted};
use crate::ui::root::AppRoot;
use crate::ui::theme::theme_for;

pub struct AllMoodsPage {
    #[allow(dead_code)]
    core: CoreRef,
    root: Entity<AppRoot>,
    title: String,
    items: Vec<Category>,
    filter: String,
}

impl AllMoodsPage {
    pub fn new(core: CoreRef, root: Entity<AppRoot>, title: String, items: Vec<Category>, _cx: &mut Context<Self>) -> Self {
        Self { core, root, title, items, filter: String::new() }
    }

    pub fn set_filter(&mut self, text: &str, cx: &mut Context<Self>) {
        self.filter = text.trim().to_lowercase();
        cx.notify();
    }

    fn render_list(&self, theme: &crate::ui::theme::AppTheme, cx: &mut Context<Self>) -> AnyElement {
        let visible: Vec<&Category> = self
            .items
            .iter()
            .filter(|item| self.filter.is_empty() || item.title.to_lowercase().contains(&self.filter))
            .collect();
        if visible.is_empty() {
            return div()
                .w_full()
                .flex()
                .justify_center()
                .py(px(48.0))
                .child(muted(tr!("No results"), 14.0, theme))
                .into_any_element();
        }
        let hover = theme.hover;
        let mut list = div()
            .w_full()
            .rounded(px(12.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.card_bg)
            .overflow_hidden()
            .flex()
            .flex_col();
        for (idx, item) in visible.into_iter().enumerate() {
            if idx > 0 {
                list = list.child(div().w_full().h(px(1.0)).bg(theme.border));
            }
            let title = item.title.clone();
            let params = item.params.clone();
            let click = cx.listener(move |this, _: &ClickEvent, _window, cx| {
                let title = title.clone();
                let params = params.clone();
                this.root.update(cx, |root, cx| root.open_category(title, params, cx));
            });
            list = list.child(
                div()
                    .id(format!("mood-row-{idx}-{}", item.params))
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(16.0))
                    .py(px(13.0))
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .on_click(click)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(14.0))
                            .text_color(theme.fg)
                            .truncate()
                            .child(item.title.clone()),
                    )
                    .child(icon(IconName::ChevronRight, 16.0, theme.dim_fg)),
            );
        }
        list.into_any_element()
    }
}

impl Render for AllMoodsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme_for(cx);
        let content = div()
            .w_full()
            .max_w(px(1024.0))
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .px(px(24.0))
            .py(px(24.0))
            .child(
                div()
                    .text_size(px(28.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.fg)
                    .mb(px(8.0))
                    .child(display_title(&self.title)),
            )
            .child(self.render_list(&theme, cx));
        div()
            .id("all-moods-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(div().w_full().flex().justify_center().child(content))
            .into_any_element()
    }
}

pub fn display_title(title: &str) -> String {
    tr!("All {title}", title = title)
}
