#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod git;
mod graph;
mod history;
mod settings;
mod theme;
mod time;
mod ui;
mod undo;
mod version;
mod watcher;

use gpui_kit::assets::AllAssets;

use settings::SettingsStore;
use ui::workspace::open_main_window;

fn main() {
    if let Some(exit_code) = git::askpass::run_as_helper() {
        std::process::exit(exit_code);
    }
    let application = gpui_kit::application().with_assets(AllAssets);
    application.on_reopen(|cx| {
        if cx.windows().is_empty() {
            open_main_window(cx);
        }
    });
    application.run(|cx| {
        actions::bind_keys(cx);
        gpui_kit::init(cx);
        theme::init(cx);
        SettingsStore::init(cx);
        theme::set_appearance(SettingsStore::preferences(cx).appearance, cx);
        actions::init(cx);
        if let Some(prompts) = git::askpass::start() {
            ui::credential_dialog::watch(prompts, cx);
        }
        open_main_window(cx);
        cx.activate(true);
    });
}
