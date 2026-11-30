use std::path::{Path, PathBuf};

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

const TAB_BAR_HEIGHT: f32 = 32.;
const TAB_MAX_WIDTH: f32 = 240.;
const TAB_GROUP: &str = "repository-tab";

#[derive(Clone)]
struct DraggedTab {
    path: PathBuf,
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
pub struct TabBar;

impl RenderOnce for TabBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        let (entries, active) = SettingsStore::active_profile(cx)
            .map(|profile| (profile.tabs.clone(), profile.active_repository.clone()))
            .unwrap_or_default();
        let scroll = window
            .use_keyed_state("tab-strip-scroll", cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        let revealed = window.use_keyed_state("tab-strip-revealed", cx, |_, _| None::<PathBuf>);
        if *revealed.read(cx) != active {
            let index = active.as_deref().and_then(|active| {
                entries.iter().position(|entry| match entry {
                    TabEntry::Repository { path } => path == active,
                    TabEntry::Folder { repositories, .. } => {
                        repositories.iter().any(|path| path == active)
                    }
                })
            });
            if let Some(index) = index {
                scroll.scroll_to_item(index);
            }
            let active = active.clone();
            revealed.update(cx, |revealed, _| *revealed = active);
        }

        let tabs = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| match entry {
                TabEntry::Repository { path } => {
                    repository_tab(index, path, active.as_deref() == Some(path), &palette)
                        .into_any_element()
                }
                TabEntry::Folder { name, repositories } => {
                    folder_tab(index, name, repositories, active.as_deref(), &palette)
                        .into_any_element()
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
                            .track_scroll(&scroll)
                            .children(tabs)
                            .when(active.is_none(), |strip| strip.child(start_tab(&palette))),
                    )
                    .child(ScrollableMask::vertical_wheel(&scroll)),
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
                        let path = dragged.path.clone();
                        SettingsStore::update_profile(cx, |profile| {
                            profile.move_repository(&path, None)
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
    let label: SharedString = repository_label(path).into();
    let dragged = DraggedTab {
        path: path.to_path_buf(),
        label: label.clone(),
    };
    let drop_target = palette.drop_target;
    let activated = path.to_path_buf();
    let closed_by_button = path.to_path_buf();
    let closed_by_middle_click = path.to_path_buf();
    let dropped_before = path.to_path_buf();
    let menu_path = path.to_path_buf();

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
        .on_click(move |_, _, cx| activate(Some(&activated), cx))
        .on_mouse_down(MouseButton::Middle, move |_, _, cx| {
            close(&closed_by_middle_click, cx)
        })
        .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
        .drag_over::<DraggedTab>(move |style, _, _, _| style.bg(drop_target))
        .on_drop(move |dragged: &DraggedTab, _, cx| {
            let moved = dragged.path.clone();
            let before = dropped_before.clone();
            SettingsStore::update_profile(cx, |profile| {
                profile.move_repository(&moved, Some(&before))
            });
        })
        .context_menu(move |menu, _, cx| repository_menu(menu, &menu_path, cx))
}

fn repository_menu(menu: PopupMenu, path: &Path, cx: &App) -> PopupMenu {
    let folders = SettingsStore::active_profile(cx)
        .map(|profile| profile.folder_names())
        .unwrap_or_default();
    let closed = path.to_path_buf();
    let kept = path.to_path_buf();
    let grouped = path.to_path_buf();

    let mut menu = menu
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
    let active_inside = active
        .filter(|active| repositories.iter().any(|path| path == active))
        .map(Path::to_path_buf);
    let label: SharedString = match &active_inside {
        Some(active) => format!("{name} / {}", repository_label(active)).into(),
        None => name.to_string().into(),
    };
    let drop_target = palette.drop_target;
    let dropped_into = name.to_string();
    let dropdown_folder = name.to_string();
    let menu_folder = name.to_string();
    let dropdown_repositories = repositories.to_vec();
    let menu_repositories = repositories.to_vec();
    let dropdown_active = active_inside.clone();
    let menu_active = active_inside.clone();
    let closed = active_inside.clone();

    tab_frame(active_inside.is_some(), palette)
        .id(("folder-tab", index))
        .max_w(px(TAB_MAX_WIDTH * 1.5))
        .drag_over::<DraggedTab>(move |style, _, _, _| style.bg(drop_target))
        .on_drop(move |dragged: &DraggedTab, _, cx| {
            let moved = dragged.path.clone();
            let folder = dropped_into.clone();
            SettingsStore::update_profile(cx, |profile| profile.move_to_folder(&moved, &folder));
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
                .dropdown_menu(move |menu, _, _| {
                    folder_menu(
                        menu,
                        &dropdown_folder,
                        &dropdown_repositories,
                        dropdown_active.as_deref(),
                    )
                }),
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
        .context_menu(move |menu, _, _| {
            folder_menu(
                menu,
                &menu_folder,
                &menu_repositories,
                menu_active.as_deref(),
            )
        })
}

fn folder_menu(
    menu: PopupMenu,
    folder: &str,
    repositories: &[PathBuf],
    active: Option<&Path>,
) -> PopupMenu {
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
