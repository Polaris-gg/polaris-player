//! Stream Info dialog: what is playing and how the audio pipeline sees it.
//!
//! The pipeline half comes from `Player::stream_debug`, which asks the audio
//! engine through `AudioCommand::Describe`. The short form is shown; Copy
//! fetches the full signed URI and puts it on the clipboard.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::StyledExt as _;
use gpui_kit::component::label::Label;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogAction, DialogFooter};
use gpui_kit::component::notification::Notification;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::core::CoreRef;
use crate::player::Player;
use crate::ui::theme::theme;

/// Fetch the current stream description and open the dialog over `window`.
pub fn open_stream_info(core: &CoreRef, window: &mut Window, cx: &mut App) {
    let core = core.clone();
    let window_handle = window.window_handle();
    cx.spawn(async move |cx| {
        let text = core.player.stream_debug(false).await;
        let player = core.player.clone();
        let _ = window_handle.update(cx, |_, window, cx| {
            open_stream_dialog(player, window_handle, window, cx, text);
        });
    })
    .detach();
}

fn open_stream_dialog(
    player: Rc<Player>,
    window_handle: AnyWindowHandle,
    window: &mut Window,
    cx: &mut App,
    text: String,
) {
    let lines = wrap_lines(&text, 78);
    let open_builder = move |dialog: Dialog, _window: &mut Window, cx: &mut App| {
        let theme = theme(cx);
        let lines = lines.clone();
        let player = player.clone();
        let body = div()
            .id("stream-info-body")
            .v_flex()
            .gap(px(2.0))
            .w_full()
            .max_h(px(420.0))
            .overflow_y_scroll()
            .children(lines.into_iter().enumerate().map(|(index, line)| {
                div()
                    .w_full()
                    .child(
                        Label::new(line)
                            .id(("stream-info-line", index))
                            .selectable(true)
                            .text_size(px(12.0))
                            .font_family("monospace")
                            .text_color(theme.fg),
                    )
                    .into_any_element()
            }));

        let copy_player = player.clone();
        let copy_footer = Button::new("stream-info-copy")
            .label("Copy")
            .icon(IconName::Copy)
            .on_click(move |_, _, cx| {
                let player = copy_player.clone();
                cx.spawn(async move |cx| {
                    let full = player.stream_debug(true).await;
                    let _ = window_handle.update(cx, |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(full));
                        window.push_notification(
                            Notification::info("Stream info copied").autohide(true),
                            cx,
                        );
                    });
                })
                .detach();
            });

        dialog
            .title("Stream Info")
            .w(px(620.0))
            .child(body)
            .footer(
                DialogFooter::new().child(copy_footer).child(
                    DialogAction::new()
                        .child(Button::new("stream-info-close").label("Close").primary()),
                ),
            )
            .on_ok(|_, _, _| true)
            .overlay_closable(true)
    };
    window.open_dialog(cx, open_builder);
}

/// Hard-wrap long lines so the dialog stays readable without horizontal scroll.
fn wrap_lines(text: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        if line.chars().count() <= width {
            out.push(line.to_owned());
            continue;
        }
        let mut chunk = String::new();
        for ch in line.chars() {
            chunk.push(ch);
            if chunk.chars().count() >= width {
                out.push(std::mem::take(&mut chunk));
            }
        }
        if !chunk.is_empty() {
            out.push(chunk);
        }
    }
    if out.is_empty() {
        out.push("No stream information available.".to_owned());
    }
    out
}
