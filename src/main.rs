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

use gpui_kit::assets::AllAssets;
use gpui_kit::component::TitleBar;
use gpui_kit::{App, AppContext, Bounds, WindowBounds, WindowDecorations, WindowOptions, px, size};

use settings::SettingsStore;
use ui::workspace::Workspace;

const APP_ID: &str = "gitrsui";

fn main() {
    if let Some(exit_code) = git::askpass::run_as_helper() {
        std::process::exit(exit_code);
    }
    gpui_kit::application().with_assets(AllAssets).run(|cx| {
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

fn open_main_window(cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(960.), px(600.))),
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(APP_ID.to_string()),
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| Workspace::new(window, cx))
    })
    .expect("failed to open the main window");
}
