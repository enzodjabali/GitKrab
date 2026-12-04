use std::path::{Path, PathBuf};

use gpui_kit::component::WindowExt;
use gpui_kit::component::notification::Notification;
use gpui_kit::{App, AppContext, Window};

use crate::terminal;

pub fn in_file_manager(folder: &Path, cx: &App) {
    cx.open_with_system(folder);
}

pub fn in_terminal(folder: PathBuf, window: &mut Window, cx: &mut App) {
    window
        .spawn(cx, async move |cx| {
            let opened = cx
                .background_spawn(async move { terminal::open(&folder) })
                .await;
            if let Err(error) = opened {
                cx.update(|window, cx| window.push_notification(Notification::error(error), cx))
                    .ok();
            }
        })
        .detach();
}
