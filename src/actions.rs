use gpui_kit::{Action, App, KeyBinding, Window, actions};

use crate::settings::SettingsStore;
use crate::ui::repository_dialogs::{browse_for_repository, open_clone_dialog, open_init_dialog};

actions!(
    gitrsui,
    [
        NewTab,
        CloseTab,
        NextTab,
        PreviousTab,
        OpenRepository,
        CloneRepository,
        InitRepository
    ]
);

pub fn init(cx: &mut App) {
    let shortcuts: [(&str, Box<dyn Action>); 7] = [
        ("secondary-t", Box::new(NewTab)),
        ("secondary-w", Box::new(CloseTab)),
        ("ctrl-tab", Box::new(NextTab)),
        ("ctrl-shift-tab", Box::new(PreviousTab)),
        ("secondary-o", Box::new(OpenRepository)),
        ("secondary-shift-o", Box::new(CloneRepository)),
        ("secondary-shift-n", Box::new(InitRepository)),
    ];
    let bindings: Vec<KeyBinding> = shortcuts
        .into_iter()
        .filter_map(|(keys, action)| KeyBinding::load(keys, action, None, false, None, cx).ok())
        .collect();
    cx.bind_keys(bindings);

    cx.on_action(|_: &NewTab, cx| {
        SettingsStore::update_profile(cx, |profile| profile.active_repository = None);
    });
    cx.on_action(|_: &CloseTab, cx| {
        SettingsStore::update_profile(cx, |profile| {
            if let Some(active) = profile.active_repository.clone() {
                profile.close_repository(&active);
            }
        });
    });
    cx.on_action(|_: &NextTab, cx| {
        SettingsStore::update_profile(cx, |profile| profile.cycle_repository(true));
    });
    cx.on_action(|_: &PreviousTab, cx| {
        SettingsStore::update_profile(cx, |profile| profile.cycle_repository(false));
    });
    cx.on_action(|_: &OpenRepository, cx| in_active_window(cx, browse_for_repository));
    cx.on_action(|_: &CloneRepository, cx| in_active_window(cx, open_clone_dialog));
    cx.on_action(|_: &InitRepository, cx| in_active_window(cx, open_init_dialog));
}

fn in_active_window(cx: &mut App, action: fn(&mut Window, &mut App)) {
    if SettingsStore::active_profile(cx).is_none() {
        return;
    }
    cx.defer(move |cx| {
        if let Some(window) = cx.active_window() {
            window.update(cx, |_, window, cx| action(window, cx)).ok();
        }
    });
}
