use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableMask;
use gpui_kit::component::{Icon, InteractiveElementExt, Sizable, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, Render,
    RenderOnce, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::settings::{SettingsStore, TabEntry};
use crate::theme::Palette;
use crate::ui::dialog::{TextPrompt, open_text_prompt};
use crate::ui::open_folder;

const TAB_BAR_HEIGHT: f32 = 32.;
const TAB_MAX_WIDTH: f32 = 240.;
const TAB_GROUP: &str = "repository-tab";

#[derive(Clone)]
struct DraggedTab {
    path: Rc<Path>,
    label: SharedString,
}

impl Render for DraggedTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        h_flex()
            .h(px(TAB_BAR_HEIGHT))
            .px_3()
            .gap_2()
            .rounded_md()
            .bg(palette.toolbar)
            .text_base()
            .text_color(palette.text_strong)
            .child(Icon::new(IconName::FolderGit2).small())
            .child(self.label.clone())
    }
}

#[derive(IntoElement)]
pub struct TabBar {
    scroll: ScrollHandle,
}

impl TabBar {
    pub fn new(scroll: ScrollHandle) -> Self {
        Self { scroll }
    }
}

impl RenderOnce for TabBar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let profile = SettingsStore::active_profile(cx);
        let entries = profile
            .map(|profile| profile.tabs.as_slice())
            .unwrap_or_default();
        let active = profile.and_then(|profile| profile.active_repository.as_deref());

        let tabs = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| match entry {
                TabEntry::Repository { path } => {
                    repository_tab(index, path, active == Some(path.as_path()), &palette)
                        .into_any_element()
                }
                TabEntry::Folder { name, repositories } => {
                    folder_tab(index, name, repositories, active, &palette).into_any_element()
                }
            });

        h_flex()
            .h(px(TAB_BAR_HEIGHT))
            .flex_shrink_0()
            .bg(palette.tab_bar)
            .border_b_1()
            .border_color(palette.separator)
            .overflow_hidden()
            .child(
                div()
                    .relative()
                    .h_full()
                    .min_w_0()
                    .child(
                        h_flex()
                            .id("tab-strip")
                            .h_full()
                            .overflow_x_scroll()
                            .lock_scroll_axis()
                            .track_scroll(&self.scroll)
                            .children(tabs)
                            .when(active.is_none(), |strip| strip.child(start_tab(&palette))),
                    )
                    .child(ScrollableMask::vertical_wheel(&self.scroll)),
            )
            .child(
                Button::new("new-tab")
                    .cursor_pointer()
                    .ghost()
                    .small()
                    .mx_1()
                    .icon(IconName::Plus)
                    .tooltip("New tab")
                    .on_click(|_, _, cx| activate(None, cx)),
            )
            .child(
                div()
                    .id("tab-bar-end")
                    .flex_1()
                    .h_full()
                    .drag_over::<DraggedTab>(move |style, _, _, _| style.bg(palette.drop_target))
                    .on_drop(|dragged: &DraggedTab, _, cx| {
                        SettingsStore::update_profile(cx, |profile| {
                            profile.move_repository(&dragged.path, None)
                        });
                    }),
            )
    }
}

pub fn repository_label(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn activate(repository: Option<&Path>, cx: &mut App) {
    let repository = repository.map(Path::to_path_buf);
    SettingsStore::update_profile(cx, |profile| profile.active_repository = repository);
}

fn close(repository: &Path, cx: &mut App) {
    SettingsStore::update_profile(cx, |profile| profile.close_repository(repository));
}

fn tab_frame(active: bool, palette: &Palette) -> gpui_kit::Div {
    h_flex()
        .h_full()
        .flex_shrink_0()
        .gap_2()
        .border_r_1()
        .border_color(palette.separator)
        .text_base()
        .map(|tab| {
            if active {
                tab.bg(palette.toolbar).text_color(palette.text_strong)
            } else {
                let hover = palette.hover;
                let text = palette.text;
                tab.text_color(palette.text_muted)
                    .hover(move |tab| tab.bg(hover).text_color(text))
            }
        })
}

fn start_tab(palette: &Palette) -> impl IntoElement {
    tab_frame(true, palette).px_3().child("New Tab")
}

fn repository_tab(
    index: usize,
    path: &Path,
    active: bool,
    palette: &Palette,
) -> impl IntoElement + use<> {
    let path: Rc<Path> = path.into();
    let label: SharedString = repository_label(&path).into();
    let dragged = DraggedTab {
        path: path.clone(),
        label: label.clone(),
    };
    let drop_target = palette.drop_target;
    let closed_by_button = path.clone();
    let closed_by_middle_click = path.clone();
    let dropped_before = path.clone();
    let menu_path = path.clone();

    tab_frame(active, palette)
        .id(("repository-tab", index))
        .group(TAB_GROUP)
        .max_w(px(TAB_MAX_WIDTH))
        .pl_3()
        .pr_1()
        .cursor_pointer()
        .child(Icon::new(IconName::FolderGit2).small())
        .child(div().truncate().child(label))
        .child(
            div()
                .when(!active, |button| {
                    button
                        .invisible()
                        .group_hover(TAB_GROUP, |button| button.visible())
                })
                .child(
                    Button::new(("close-tab", index))
                        .cursor_pointer()
                        .ghost()
                        .xsmall()
                        .icon(IconName::X)
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            close(&closed_by_button, cx);
                        }),
                ),
        )
        .on_click(move |_, _, cx| activate(Some(&*path), cx))
        .on_mouse_down(MouseButton::Middle, move |_, _, cx| {
            close(&closed_by_middle_click, cx)
        })
        .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
        .drag_over::<DraggedTab>(move |style, _, _, _| style.bg(drop_target))
        .on_drop(move |dragged: &DraggedTab, _, cx| {
            SettingsStore::update_profile(cx, |profile| {
                profile.move_repository(&dragged.path, Some(&*dropped_before))
            });
        })
        .context_menu(move |menu, _, cx| repository_menu(menu, &menu_path, cx))
}

fn repository_menu(menu: PopupMenu, path: &Path, cx: &App) -> PopupMenu {
    let folders = SettingsStore::active_profile(cx)
        .map(|profile| profile.folder_names())
        .unwrap_or_default();
    let shown = path.to_path_buf();
    let opened_in_terminal = path.to_path_buf();
    let closed = path.to_path_buf();
    let kept = path.to_path_buf();
    let grouped = path.to_path_buf();

    let mut menu = menu
        .item(
            PopupMenuItem::new("Open in file manager")
                .icon(IconName::FolderOpen)
                .on_click(move |_, _, cx| open_folder::in_file_manager(&shown, cx)),
        )
        .item(
            PopupMenuItem::new("Open in terminal")
                .icon(IconName::SquareTerminal)
                .on_click(move |_, window, cx| {
                    open_folder::in_terminal(opened_in_terminal.clone(), window, cx)
                }),
        )
        .separator()
        .item(PopupMenuItem::new("Close").on_click(move |_, _, cx| close(&closed, cx)))
        .item(
            PopupMenuItem::new("Close other tabs").on_click(move |_, _, cx| {
                let kept = kept.clone();
                SettingsStore::update_profile(cx, |profile| {
                    profile.close_other_repositories(&kept)
                });
            }),
        )
        .separator()
        .label("Move to folder");
    for folder in folders {
        let moved = path.to_path_buf();
        menu = menu.item(
            PopupMenuItem::new(folder.clone())
                .icon(IconName::Folder)
                .on_click(move |_, _, cx| {
                    let moved = moved.clone();
                    let folder = folder.clone();
                    SettingsStore::update_profile(cx, |profile| {
                        profile.move_to_folder(&moved, &folder)
                    });
                }),
        );
    }
    menu.item(
        PopupMenuItem::new("New folder...")
            .icon(IconName::FolderPlus)
            .on_click(move |_, window, cx| open_new_folder_prompt(grouped.clone(), window, cx)),
    )
}

fn open_new_folder_prompt(repository: PathBuf, window: &mut Window, cx: &mut App) {
    let prompt = TextPrompt {
        title: "New folder",
        label: "Folder name",
        value: String::new(),
        confirm_label: "Create folder",
    };
    open_text_prompt(prompt, window, cx, move |name, _, cx| {
        let repository = repository.clone();
        let name = name.to_string();
        SettingsStore::update_profile(cx, |profile| profile.move_to_folder(&repository, &name));
        Ok(())
    });
}

fn folder_tab(
    index: usize,
    name: &str,
    repositories: &[PathBuf],
    active: Option<&Path>,
    palette: &Palette,
) -> impl IntoElement + use<> {
    let active_inside = active.filter(|active| repositories.iter().any(|path| path == active));
    let label: SharedString = match active_inside {
        Some(active) => format!("{name} / {}", repository_label(active)).into(),
        None => name.to_string().into(),
    };
    let drop_target = palette.drop_target;
    let folder: Rc<str> = name.into();
    let dropped_into = folder.clone();
    let dropdown_folder = folder.clone();
    let closed = active_inside.map(Path::to_path_buf);

    tab_frame(active_inside.is_some(), palette)
        .id(("folder-tab", index))
        .max_w(px(TAB_MAX_WIDTH * 1.5))
        .drag_over::<DraggedTab>(move |style, _, _, _| style.bg(drop_target))
        .on_drop(move |dragged: &DraggedTab, _, cx| {
            SettingsStore::update_profile(cx, |profile| {
                profile.move_to_folder(&dragged.path, &dropped_into)
            });
        })
        .child(
            Button::new(("folder-button", index))
                .cursor_pointer()
                .ghost()
                .small()
                .mx_1()
                .child(
                    h_flex()
                        .gap_2()
                        .text_base()
                        .child(Icon::new(IconName::Folder).small())
                        .child(div().truncate().child(label))
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.text_muted)
                                .child(repositories.len().to_string()),
                        )
                        .child(Icon::new(IconName::ChevronDown).xsmall()),
                )
                .dropdown_menu(move |menu, _, cx| folder_menu(menu, &dropdown_folder, cx)),
        )
        .children(closed.map(|closed| {
            Button::new(("close-folder-tab", index))
                .cursor_pointer()
                .ghost()
                .xsmall()
                .mr_1()
                .icon(IconName::X)
                .on_click(move |_, _, cx| close(&closed, cx))
        }))
        .context_menu(move |menu, _, cx| folder_menu(menu, &folder, cx))
}

fn folder_menu(menu: PopupMenu, folder: &str, cx: &App) -> PopupMenu {
    let profile = SettingsStore::active_profile(cx);
    let repositories = profile
        .map(|profile| profile.folder_repositories(folder))
        .unwrap_or_default();
    let active = profile
        .and_then(|profile| profile.active_repository.as_deref())
        .filter(|active| repositories.iter().any(|path| path == active));
    let mut menu = menu;
    for repository in repositories {
        let activated = repository.clone();
        menu = menu.item(
            PopupMenuItem::new(repository_label(repository))
                .icon(IconName::FolderGit2)
                .checked(active == Some(repository.as_path()))
                .on_click(move |_, _, cx| activate(Some(&activated), cx)),
        );
    }
    menu = menu.separator();
    if let Some(active) = active {
        let removed = active.to_path_buf();
        menu = menu.item(
            PopupMenuItem::new(format!(
                "Move {} out of the folder",
                repository_label(active)
            ))
            .on_click(move |_, _, cx| {
                let removed = removed.clone();
                SettingsStore::update_profile(cx, |profile| profile.remove_from_folder(&removed));
            }),
        );
    }
    let renamed = folder.to_string();
    let ungrouped = folder.to_string();
    let closed = folder.to_string();
    menu.item(
        PopupMenuItem::new("Rename folder...")
            .on_click(move |_, window, cx| open_rename_folder_prompt(renamed.clone(), window, cx)),
    )
    .item(
        PopupMenuItem::new("Ungroup folder").on_click(move |_, _, cx| {
            let folder = ungrouped.clone();
            SettingsStore::update_profile(cx, |profile| profile.ungroup_folder(&folder));
        }),
    )
    .item(
        PopupMenuItem::new("Close folder").on_click(move |_, _, cx| {
            let folder = closed.clone();
            SettingsStore::update_profile(cx, |profile| profile.close_folder(&folder));
        }),
    )
}

fn open_rename_folder_prompt(folder: String, window: &mut Window, cx: &mut App) {
    let prompt = TextPrompt {
        title: "Rename folder",
        label: "Folder name",
        value: folder.clone(),
        confirm_label: "Rename",
    };
    open_text_prompt(prompt, window, cx, move |name, _, cx| {
        let taken = SettingsStore::active_profile(cx).is_some_and(|profile| {
            name != folder && profile.folder_names().iter().any(|n| n == name)
        });
        if taken {
            return Err("A folder with this name already exists".into());
        }
        let folder = folder.clone();
        let name = name.to_string();
        SettingsStore::update_profile(cx, |profile| profile.rename_folder(&folder, &name));
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
    use gpui_kit::{
        AppContext, Context, IntoElement, MouseButton, ParentElement, Render, Role, ScrollHandle,
        Styled, TestAppContext, Window, WindowOptions, div, point, px,
    };

    use super::TabBar;
    use crate::settings::{Profile, Settings, SettingsStore, TabEntry};
    use crate::{theme, ui};

    struct Strip;

    impl Render for Strip {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(TabBar::new(ScrollHandle::new()))
        }
    }

    fn settings_with_tabs(paths: &[&str], active: &str) -> Settings {
        let profile = Profile {
            id: 1,
            name: "Work".into(),
            tabs: paths
                .iter()
                .map(|path| TabEntry::Repository { path: path.into() })
                .collect(),
            active_repository: Some(PathBuf::from(active)),
            ..Profile::default()
        };
        Settings {
            profiles: vec![profile],
            active_profile: Some(1),
            ..Settings::default()
        }
    }

    #[gpui_kit::test]
    fn the_menu_of_a_background_tab_opens_it_in_the_file_manager_or_a_terminal(
        cx: &mut TestAppContext,
    ) {
        let settings = settings_with_tabs(&["/work/first", "/work/second repo"], "/work/first");
        let (handle, _) = cx.update(|cx| {
            ui::init(cx);
            theme::init(cx);
            SettingsStore::keep_in_memory(settings, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Strip)).unwrap()
        });
        cx.run_until_parked();

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let close_button = window.find(("close-tab", 1_usize)).bounds();
            let inside_tab = point(close_button.left() - px(40.), close_button.center().y);
            window.pointer_down(inside_tab, MouseButton::Right, cx);
            window.pointer_up(inside_tab, MouseButton::Right, cx);
        })
        .unwrap();
        cx.run_until_parked();

        let labels = cx
            .update_window(handle, |_, window, cx| {
                window.render_frame(cx);
                window
                    .find_all_by_role(Role::MenuItem)
                    .iter()
                    .map(|item| item.label().unwrap_or_default().to_string())
                    .collect::<Vec<_>>()
            })
            .unwrap();

        assert_eq!(
            labels[..4],
            ["Open in file manager", "Open in terminal", "", "Close"]
        );
    }
}
