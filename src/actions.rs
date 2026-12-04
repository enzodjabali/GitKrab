use gpui_kit::base::Root;
use gpui_kit::component::{GlobalState, WindowExt};
use gpui_kit::{Action, App, Context, KeyBinding, Keystroke, Menu, MenuItem, Window, actions};

use crate::brand::APP_NAME;
use crate::settings::SettingsStore;
use crate::ui::app_dialogs::{open_about_dialog, open_preferences_dialog, open_shortcuts_dialog};
use crate::ui::repository::{RepositoryCommand, RepositoryView};
use crate::ui::repository_dialogs::{browse_for_repository, open_clone_dialog, open_init_dialog};
use crate::ui::workspace::{Workspace, open_main_window};

actions!(
    gitkrab,
    [
        NewTab,
        CloseTab,
        NextTab,
        PreviousTab,
        OpenRepository,
        CloneRepository,
        InitRepository,
        OpenPreferences,
        Quit,
        UndoLast,
        RedoLast,
        FetchAll,
        PullChanges,
        PushChanges,
        CreateBranch,
        StashChanges,
        PopStash,
        StageAll,
        UnstageAll,
        RefreshRepository,
        SearchCommits,
        OpenFolder,
        OpenTerminal,
        ToggleSidebar,
        ToggleDetails,
        ShowShortcuts,
        ShowAbout
    ]
);

const REDO_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-shift-z"
} else {
    "ctrl-y"
};
const OPEN_FOLDER_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-alt-o"
} else {
    "alt-o"
};

pub struct Shortcut {
    pub keys: &'static str,
    pub description: &'static str,
    action: fn() -> Box<dyn Action>,
}

impl Shortcut {
    pub fn keystroke(&self, cx: &App) -> Option<Keystroke> {
        Keystroke::parse_with_os(self.keys, cx.platform_info().os).ok()
    }
}

pub const SHORTCUTS: [Shortcut; 23] = [
    shortcut("secondary-t", "Open a new tab", || Box::new(NewTab)),
    shortcut("secondary-w", "Close the tab", || Box::new(CloseTab)),
    shortcut("ctrl-tab", "Go to the next tab", || Box::new(NextTab)),
    shortcut("ctrl-shift-tab", "Go to the previous tab", || {
        Box::new(PreviousTab)
    }),
    shortcut("secondary-o", "Open a repository", || {
        Box::new(OpenRepository)
    }),
    shortcut("secondary-shift-o", "Clone a repository", || {
        Box::new(CloneRepository)
    }),
    shortcut("secondary-shift-n", "Start a local repository", || {
        Box::new(InitRepository)
    }),
    shortcut(OPEN_FOLDER_KEYS, "Open the repository folder", || {
        Box::new(OpenFolder)
    }),
    shortcut("secondary-,", "Open the preferences", || {
        Box::new(OpenPreferences)
    }),
    shortcut("secondary-q", "Quit", || Box::new(Quit)),
    shortcut("secondary-z", "Undo", || Box::new(UndoLast)),
    shortcut(REDO_KEYS, "Redo", || Box::new(RedoLast)),
    shortcut("secondary-l", "Fetch every remote", || Box::new(FetchAll)),
    shortcut("secondary-shift-l", "Pull", || Box::new(PullChanges)),
    shortcut("secondary-shift-p", "Push", || Box::new(PushChanges)),
    shortcut("secondary-b", "Create a branch", || Box::new(CreateBranch)),
    shortcut("secondary-shift-s", "Stage every change", || {
        Box::new(StageAll)
    }),
    shortcut("secondary-shift-u", "Unstage every change", || {
        Box::new(UnstageAll)
    }),
    shortcut("secondary-f", "Search commits", || Box::new(SearchCommits)),
    shortcut("f5", "Refresh the repository", || {
        Box::new(RefreshRepository)
    }),
    shortcut("secondary-j", "Show or hide the left panel", || {
        Box::new(ToggleSidebar)
    }),
    shortcut("secondary-k", "Show or hide the right panel", || {
        Box::new(ToggleDetails)
    }),
    shortcut("f1", "Show the keyboard shortcuts", || {
        Box::new(ShowShortcuts)
    }),
];

const fn shortcut(
    keys: &'static str,
    description: &'static str,
    action: fn() -> Box<dyn Action>,
) -> Shortcut {
    Shortcut {
        keys,
        description,
        action,
    }
}

pub fn bind_keys(cx: &mut App) {
    let bindings: Vec<KeyBinding> = SHORTCUTS
        .iter()
        .filter_map(|shortcut| {
            KeyBinding::load(shortcut.keys, (shortcut.action)(), None, false, None, cx).ok()
        })
        .collect();
    cx.bind_keys(bindings);
}

pub fn init(cx: &mut App) {
    register_workspace_actions(cx);
    register_repository_actions(cx);

    let owned_menus = menus().into_iter().map(Menu::owned).collect();
    GlobalState::global_mut(cx).set_app_menus(owned_menus);
    cx.set_menus(menus());
}

fn register_workspace_actions(cx: &mut App) {
    cx.on_action(|_: &NewTab, cx| {
        without_dialog(cx, |_, cx| {
            SettingsStore::update_profile(cx, |profile| profile.active_repository = None);
        });
    });
    cx.on_action(|_: &CloseTab, cx| {
        without_dialog(cx, |_, cx| {
            SettingsStore::update_profile(cx, |profile| {
                if let Some(active) = profile.active_repository.clone() {
                    profile.close_repository(&active);
                }
            });
        });
    });
    cx.on_action(|_: &NextTab, cx| {
        without_dialog(cx, |_, cx| {
            SettingsStore::update_profile(cx, |profile| profile.cycle_repository(true));
        });
    });
    cx.on_action(|_: &PreviousTab, cx| {
        without_dialog(cx, |_, cx| {
            SettingsStore::update_profile(cx, |profile| profile.cycle_repository(false));
        });
    });
    cx.on_action(|_: &OpenRepository, cx| without_dialog(cx, browse_for_repository));
    cx.on_action(|_: &CloneRepository, cx| without_dialog(cx, open_clone_dialog));
    cx.on_action(|_: &InitRepository, cx| without_dialog(cx, open_init_dialog));
    cx.on_action(|_: &OpenPreferences, cx| without_dialog(cx, open_preferences_dialog));
    cx.on_action(|_: &ShowShortcuts, cx| without_dialog(cx, open_shortcuts_dialog));
    cx.on_action(|_: &ShowAbout, cx| without_dialog(cx, open_about_dialog));
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &ToggleSidebar, cx| {
        SettingsStore::update_preferences(cx, |preferences| {
            preferences.show_sidebar = !preferences.show_sidebar;
        });
    });
    cx.on_action(|_: &ToggleDetails, cx| {
        SettingsStore::update_preferences(cx, |preferences| {
            preferences.show_details = !preferences.show_details;
        });
    });
}

fn register_repository_actions(cx: &mut App) {
    run_in_repository::<UndoLast>(RepositoryCommand::Undo, cx);
    run_in_repository::<RedoLast>(RepositoryCommand::Redo, cx);
    run_in_repository::<FetchAll>(RepositoryCommand::Fetch, cx);
    run_in_repository::<PullChanges>(RepositoryCommand::Pull, cx);
    run_in_repository::<PushChanges>(RepositoryCommand::Push, cx);
    run_in_repository::<CreateBranch>(RepositoryCommand::CreateBranch, cx);
    run_in_repository::<StashChanges>(RepositoryCommand::Stash, cx);
    run_in_repository::<PopStash>(RepositoryCommand::PopStash, cx);
    run_in_repository::<StageAll>(RepositoryCommand::StageAll, cx);
    run_in_repository::<UnstageAll>(RepositoryCommand::UnstageAll, cx);
    run_in_repository::<RefreshRepository>(RepositoryCommand::Refresh, cx);
    cx.on_action(|_: &SearchCommits, cx| {
        in_repository(cx, |view, window, cx| view.search_commits(window, cx));
    });
    cx.on_action(|_: &OpenFolder, cx| {
        in_repository(cx, |view, _, cx| view.open_folder(cx));
    });
    cx.on_action(|_: &OpenTerminal, cx| {
        in_repository(cx, |view, window, cx| view.open_terminal(window, cx));
    });
}

fn run_in_repository<A: Action>(command: RepositoryCommand, cx: &mut App) {
    cx.on_action(move |_: &A, cx| {
        in_repository(cx, move |view, window, cx| view.run(command, window, cx));
    });
}

fn in_repository(
    cx: &mut App,
    action: impl FnOnce(&mut RepositoryView, &mut Window, &mut Context<RepositoryView>) + 'static,
) {
    without_dialog(cx, move |window, cx| {
        let workspace = Root::read(window, cx)
            .view()
            .clone()
            .downcast::<Workspace>();
        let view = workspace
            .ok()
            .and_then(|workspace| workspace.read(cx).active_repository());
        if let Some(view) = view {
            view.update(cx, |view, cx| action(view, window, cx));
        }
    });
}

fn without_dialog(cx: &mut App, action: impl FnOnce(&mut Window, &mut App) + 'static) {
    if SettingsStore::active_profile(cx).is_none() {
        return;
    }
    cx.defer(move |cx| {
        let window = cx.active_window().or_else(|| cx.windows().first().copied());
        match window {
            Some(window) => {
                window
                    .update(cx, |_, window, cx| {
                        if !window.has_active_dialog(cx) {
                            action(window, cx);
                        }
                    })
                    .ok();
            }
            None => open_main_window(cx),
        }
    });
}

fn menus() -> Vec<Menu> {
    let about = format!("About {APP_NAME}");
    let application = [
        MenuItem::action(about.clone(), ShowAbout),
        MenuItem::separator(),
        MenuItem::action("Preferences...", OpenPreferences),
        MenuItem::separator(),
        MenuItem::action("Quit", Quit),
    ];
    let mut file = vec![
        MenuItem::action("New Tab", NewTab),
        MenuItem::action("Close Tab", CloseTab),
        MenuItem::separator(),
        MenuItem::action("Open a Repo...", OpenRepository),
        MenuItem::action("Clone a Repo...", CloneRepository),
        MenuItem::action("Start a Local Repo...", InitRepository),
        MenuItem::separator(),
        MenuItem::action("Open the Repo Folder", OpenFolder),
        MenuItem::action("Open in Terminal", OpenTerminal),
    ];
    let mut help = vec![MenuItem::action("Keyboard Shortcuts", ShowShortcuts)];
    let mut menus = Vec::new();
    if cfg!(target_os = "macos") {
        menus.push(Menu::new(APP_NAME).items(application));
    } else {
        file.extend([
            MenuItem::separator(),
            MenuItem::action("Preferences...", OpenPreferences),
            MenuItem::separator(),
            MenuItem::action("Quit", Quit),
        ]);
        help.push(MenuItem::action(about, ShowAbout));
    }
    menus.extend([
        Menu::new("File").items(file),
        Menu::new("Edit").items([
            MenuItem::action("Undo", UndoLast),
            MenuItem::action("Redo", RedoLast),
            MenuItem::separator(),
            MenuItem::action("Search Commits...", SearchCommits),
        ]),
        Menu::new("Repository").items([
            MenuItem::action("Fetch All", FetchAll),
            MenuItem::action("Pull", PullChanges),
            MenuItem::action("Push", PushChanges),
            MenuItem::separator(),
            MenuItem::action("Create a Branch...", CreateBranch),
            MenuItem::action("Stash", StashChanges),
            MenuItem::action("Pop the Latest Stash", PopStash),
            MenuItem::separator(),
            MenuItem::action("Stage All Changes", StageAll),
            MenuItem::action("Unstage All Changes", UnstageAll),
            MenuItem::separator(),
            MenuItem::action("Refresh", RefreshRepository),
        ]),
        Menu::new("View").items([
            MenuItem::action("Toggle the Left Panel", ToggleSidebar),
            MenuItem::action("Toggle the Right Panel", ToggleDetails),
        ]),
        Menu::new("Help").items(help),
    ]);
    menus
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(menu: &Menu) -> Vec<String> {
        menu.items
            .iter()
            .flat_map(|item| match item {
                MenuItem::Action { name, .. } => vec![name.to_string()],
                MenuItem::Submenu(submenu) => names(submenu),
                MenuItem::Separator | MenuItem::SystemMenu(_) => Vec::new(),
            })
            .chain([menu.name.to_string()])
            .collect()
    }

    #[test]
    fn menus_spell_the_application_name_with_a_capital() {
        let names: Vec<String> = menus().iter().flat_map(names).collect();
        assert!(names.iter().any(|name| name == "About GitKrab"));
        assert!(names.iter().all(|name| !name.contains("gitkrab")));
    }
}
