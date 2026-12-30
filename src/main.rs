//! Mixtapes entry point. Temporary core-check stub; replaced by the full GPUI
//! window once the UI modules land.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[macro_use]
mod i18n;

mod audio;
mod bootstrap;
mod discord;
mod downloads;
mod local_library;
mod lyrics;
mod model;
mod net;
mod paths;
mod player;
mod queue;
mod scrobbler;
mod session;
mod state;
mod tasks;
mod ui;

use gpui_kit::component::label::Label;
use gpui_kit::*;

struct Hello;

impl Render for Hello {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .child(Label::new("Mixtapes"))
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(ui::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            bootstrap::cap_malloc_arenas();
            bootstrap::raise_fd_limit();
            let paths = paths::Paths::discover();
            bootstrap::init_logging(&paths);
            i18n::init(&paths);
            tasks::init(cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Hello))
                .detach_and_log_err(cx);
        });
}
