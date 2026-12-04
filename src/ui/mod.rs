pub mod app_dialogs;
pub mod avatar;
pub mod clickable;
pub mod credential_dialog;
pub mod dialog;
pub mod folder_browser;
pub mod onboarding;
pub mod open_folder;
pub mod open_request;
pub mod profile_form;
pub mod profile_menu;
pub mod repository;
pub mod repository_dialogs;
pub mod segmented;
pub mod spinner;
pub mod start_page;
pub mod tab_bar;
pub mod window_placement;
pub mod workspace;

use gpui_kit::App;

pub fn init(cx: &mut App) {
    gpui_kit::init(cx);
    dialog::init(cx);
    open_request::init(cx);
    cx.on_app_quit(|_| {
        repository::forget_opened_files();
        async {}
    })
    .detach();
}
