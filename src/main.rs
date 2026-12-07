#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod avatars;
mod brand;
mod command_line;
mod file_kind;
mod git;
mod graph;
mod graphics;
mod history;
mod instance;
mod memory;
mod pdf;
mod settings;
#[cfg(target_os = "linux")]
mod system_clipboard;
mod terminal;
#[cfg(all(test, unix))]
mod test_program;
mod theme;
mod time;
mod ui;
mod undo;
mod version;
mod watcher;

use brand::APP_NAME;
use command_line::{OpenRequest, PROGRAM};
use gpui_kit::assets::AllAssets;
use instance::{Channel, Claim, HandOver, Instance};
use settings::SettingsStore;
use ui::workspace::open_main_window;

fn main() {
    memory::configure_allocator();
    if let Some(exit_code) = git::askpass::run_as_helper() {
        std::process::exit(exit_code);
    }
    let detached = command_line::take_detached_marker();
    let request =
        command_line::request_from_command_line().unwrap_or_else(|code| std::process::exit(code));
    let requests =
        become_the_running_instance(&request, detached).map(Instance::accept_in_background);
    graphics::avoid_software_vulkan_on_x11();
    let application = gpui_kit::application().with_assets(AllAssets);
    application.on_reopen(|cx| {
        if cx.windows().is_empty() {
            open_main_window(cx);
        }
    });
    application.run(move |cx| {
        actions::bind_keys(cx);
        ui::init(cx);
        theme::init(cx);
        SettingsStore::init(cx);
        avatars::AvatarStore::init(cx);
        theme::apply_saved_appearance(cx);
        actions::init(cx);
        if let Some(prompts) = git::askpass::start() {
            ui::credential_dialog::watch(prompts, cx);
        }
        open_main_window(cx);
        ui::open_request::listen(requests, request, cx);
        cx.activate(true);
    });
}

fn become_the_running_instance(request: &OpenRequest, detached: bool) -> Option<Instance> {
    let config_directory = settings::prepare_config_directory();
    let channel = Channel::for_config_directory(&config_directory);
    match channel.hand_over(request) {
        HandOver::Delivered => std::process::exit(0),
        HandOver::Refused => exit_refused(),
        HandOver::NoInstance(_) => {}
    }
    if !command_line::display_available() {
        eprintln!(
            "{PROGRAM}: no display to open the window on, neither DISPLAY nor WAYLAND_DISPLAY is set"
        );
        std::process::exit(1);
    }
    let in_terminal = command_line::started_from_terminal();
    if command_line::should_detach(command_line::DETACHING_SUPPORTED, detached, in_terminal)
        && command_line::detach(request, &config_directory).is_ok()
    {
        std::process::exit(0);
    }
    match channel.claim(request) {
        Ok(Claim::Owned(instance)) => Some(instance),
        Ok(Claim::HandedOver) => std::process::exit(0),
        Ok(Claim::Refused) => exit_refused(),
        Err(error) => {
            eprintln!("{PROGRAM}: other launches cannot reach this window: {error}");
            None
        }
    }
}

fn exit_refused() -> ! {
    eprintln!(
        "{PROGRAM}: the running {APP_NAME} did not accept the request, quit it and launch again"
    );
    std::process::exit(1);
}
