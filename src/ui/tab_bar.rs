use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableMask;
use gpui_kit::component::{Icon, InteractiveElementExt, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext, Context, DragMoveEvent, ElementId, Global, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Render, RenderOnce, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, TestSupportExt, Window, anchored, deferred, div, px,
};

use crate::settings::{SettingsStore, TabEntry, TabSpot};
use crate::theme::Palette;
use crate::ui::dialog::{TextPrompt, open_text_prompt};
use crate::ui::open_folder;

const TAB_BAR_HEIGHT: f32 = 32.;
const TAB_MAX_WIDTH: f32 = 240.;
const TAB_GROUP: &str = "repository-tab";
const FOLDER_PANEL_WIDTH: f32 = 260.;
const FOLDER_ROW_HEIGHT: f32 = 28.;
const PANEL_MARGIN: f32 = 8.;
const REOPEN_GUARD: Duration = Duration::from_millis(300);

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

#[derive(Clone)]
struct DraggedFolder {
    name: Rc<str>,
}

impl Render for DraggedFolder {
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
            .child(Icon::new(IconName::Folder).small())
            .child(SharedString::from(self.name.to_string()))
    }
}

#[derive(Default)]
struct OpenFolder {
    name: Option<Rc<str>>,
    dismissed: Option<(Rc<str>, Instant)>,
}

impl Global for OpenFolder {}

fn open_folder_name(cx: &App) -> Option<Rc<str>> {
    cx.try_global::<OpenFolder>()
        .and_then(|open| open.name.clone())
}

fn toggle_folder_panel(folder: &Rc<str>, window: &mut Window, cx: &mut App) {
    let now = cx.background_executor().now();
    let open = cx.default_global::<OpenFolder>();
    let just_dismissed = open.dismissed.take().is_some_and(|(name, at)| {
        name == *folder && now.saturating_duration_since(at) < REOPEN_GUARD
    });
    let was_open = open.name.as_ref() == Some(folder);
    open.name = (!was_open && !just_dismissed).then(|| folder.clone());
    window.refresh();
}

fn show_folder_panel(folder: &Rc<str>, window: &mut Window, cx: &mut App) {
    let open = cx.default_global::<OpenFolder>();
    if open.name.as_ref() != Some(folder) {
        open.name = Some(folder.clone());
        window.refresh();
    }
}

fn dismiss_folder_panel(folder: &Rc<str>, window: &mut Window, cx: &mut App) {
    let now = cx.background_executor().now();
    let open = cx.default_global::<OpenFolder>();
    if open.name.as_ref() == Some(folder) {
        open.name = None;
        open.dismissed = Some((folder.clone(), now));
        window.refresh();
    }
}

fn close_folder_panel(window: &mut Window, cx: &mut App) {
    if open_folder_name(cx).is_some() {
        cx.default_global::<OpenFolder>().name = None;
        window.refresh();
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
        let open_folder = open_folder_name(cx);

        let tabs = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| match entry {
                TabEntry::Repository { path } => {
                    repository_tab(index, path, active == Some(path.as_path()), &palette)
                        .into_any_element()
                }
                TabEntry::Folder { name, repositories } => {
                    let open = open_folder.as_deref() == Some(name.as_str());
                    folder_tab(index, name, repositories, active, open, &palette).into_any_element()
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
                    .id("tab-bar-blank")
                    .flex_1()
                    .h_full()
                    .child(
                        div()
                            .id("tab-bar-end")
                            .size_full()
                            .drag_over::<DraggedTab>(move |style, _, _, _| {
                                style.bg(palette.drop_target)
                            })
                            .drag_over::<DraggedFolder>(move |style, _, _, _| {
                                style.bg(palette.drop_target)
                            })
                            .on_drop(|dragged: &DraggedTab, window, cx| {
                                close_folder_panel(window, cx);
                                SettingsStore::update_profile(cx, |profile| {
                                    profile.move_repository(&dragged.path, None)
                                });
                            })
                            .on_drop(|dragged: &DraggedFolder, _, cx| {
                                SettingsStore::update_profile(cx, |profile| {
                                    profile.move_folder(&dragged.name, None)
                                });
                            })
                            .test_support(),
                    )
                    .context_menu(|menu, _, _| blank_area_menu(menu)),
            )
    }
}

fn blank_area_menu(menu: PopupMenu) -> PopupMenu {
    menu.item(
        PopupMenuItem::new("New tab")
            .icon(IconName::Plus)
            .on_click(|_, _, cx| activate(None, cx)),
    )
    .item(
        PopupMenuItem::new("New folder...")
            .icon(IconName::FolderPlus)
            .on_click(|_, window, cx| open_create_folder_prompt(window, cx)),
    )
}

fn open_create_folder_prompt(window: &mut Window, cx: &mut App) {
    let prompt = TextPrompt {
        title: "New folder",
        label: "Folder name",
        value: String::new(),
        confirm_label: "Create folder",
    };
    open_text_prompt(prompt, window, cx, |name, _, cx| {
        if SettingsStore::active_profile(cx).is_some_and(|profile| profile.has_folder(name)) {
            return Err("A folder with this name already exists".into());
        }
        let name = name.to_string();
        SettingsStore::update_profile(cx, |profile| {
            profile.create_folder(&name);
        });
        Ok(())
    });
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
    let folder_dropped_before = path.clone();
    let menu_path = path.clone();

    let tab = tab_frame(active, palette)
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
        .drag_over::<DraggedFolder>(move |style, _, _, _| style.bg(drop_target))
        .on_drop(move |dragged: &DraggedTab, window, cx| {
            close_folder_panel(window, cx);
            SettingsStore::update_profile(cx, |profile| {
                profile.move_repository(&dragged.path, Some(&*dropped_before))
            });
        })
        .on_drop(move |dragged: &DraggedFolder, _, cx| {
            let before = TabSpot::Repository(&folder_dropped_before);
            SettingsStore::update_profile(cx, |profile| {
                profile.move_folder(&dragged.name, Some(before))
            });
        })
        .test_support();
    with_menu(("repository-tab-menu", index), tab, move |menu, _, cx| {
        repository_menu(menu, &menu_path, cx)
    })
}

fn with_menu(
    id: impl Into<ElementId>,
    tab: impl IntoElement,
    menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .h_full()
        .flex_shrink_0()
        .child(tab)
        .context_menu(menu)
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
    open: bool,
    palette: &Palette,
) -> impl IntoElement + use<> {
    let active_inside = active.filter(|active| repositories.iter().any(|path| path == active));
    let label: SharedString = match active_inside {
        Some(active) => format!("{name} / {}", repository_label(active)).into(),
        None => name.to_string().into(),
    };
    let drop_target = palette.drop_target;
    let folder: Rc<str> = name.into();
    let toggled = folder.clone();
    let hovered_while_dragging = folder.clone();
    let dropped_into = folder.clone();
    let dropped_before = folder.clone();
    let menu_folder = folder.clone();
    let dragged = DraggedFolder {
        name: folder.clone(),
    };
    let closed = active_inside.map(Path::to_path_buf);
    let panel = open.then(|| folder_panel(folder.clone(), repositories, active_inside, palette));

    let tab = tab_frame(active_inside.is_some(), palette)
        .id(("folder-tab", index))
        .relative()
        .max_w(px(TAB_MAX_WIDTH * 1.5))
        .pl_3()
        .pr_1()
        .cursor_pointer()
        .when(open && active_inside.is_none(), |tab| {
            tab.bg(palette.hover).text_color(palette.text)
        })
        .child(Icon::new(IconName::Folder).small())
        .child(div().truncate().child(label))
        .child(
            div()
                .text_xs()
                .text_color(palette.text_muted)
                .child(repositories.len().to_string()),
        )
        .child(Icon::new(IconName::ChevronDown).xsmall())
        .children(closed.map(|closed| {
            Button::new(("close-folder-tab", index))
                .cursor_pointer()
                .ghost()
                .xsmall()
                .icon(IconName::X)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    close(&closed, cx)
                })
        }))
        .when(active_inside.is_none(), |tab| tab.pr_2())
        .on_click(move |_, window, cx| toggle_folder_panel(&toggled, window, cx))
        .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
        .on_drag_move(move |event: &DragMoveEvent<DraggedTab>, window, cx| {
            if event.bounds.contains(&event.event.position) {
                show_folder_panel(&hovered_while_dragging, window, cx);
            }
        })
        .drag_over::<DraggedTab>(move |style, _, _, _| style.bg(drop_target))
        .drag_over::<DraggedFolder>(move |style, _, _, _| style.bg(drop_target))
        .on_drop(move |dragged: &DraggedTab, window, cx| {
            close_folder_panel(window, cx);
            SettingsStore::update_profile(cx, |profile| {
                profile.move_into_folder(&dragged.path, &dropped_into, None)
            });
        })
        .on_drop(move |dragged: &DraggedFolder, _, cx| {
            SettingsStore::update_profile(cx, |profile| {
                profile.move_folder(&dragged.name, Some(TabSpot::Folder(&dropped_before)))
            });
        })
        .children(panel)
        .test_support();
    with_menu(("folder-tab-menu", index), tab, move |menu, _, cx| {
        folder_menu(menu, &menu_folder, cx)
    })
}

fn folder_panel(
    folder: Rc<str>,
    repositories: &[PathBuf],
    active: Option<&Path>,
    palette: &Palette,
) -> impl IntoElement + use<> {
    let dismissed = folder.clone();
    let entries = repositories.iter().enumerate().map(|(position, path)| {
        folder_entry(
            &folder,
            position,
            path,
            active == Some(path.as_path()),
            palette,
        )
    });
    let actions = folder_actions(&folder, repositories, active)
        .into_iter()
        .enumerate()
        .map(|(position, action)| folder_action_row(position, action, palette));
    let drop_target = palette.drop_target;
    let dropped_into = folder.clone();
    let empty = repositories.is_empty().then(|| {
        div()
            .id("folder-empty")
            .h(px(FOLDER_ROW_HEIGHT * 1.5))
            .px_2()
            .flex()
            .items_center()
            .rounded_sm()
            .text_sm()
            .text_color(palette.text_muted)
            .child("Drag repositories here")
            .drag_over::<DraggedTab>(move |style, _, _, _| style.bg(drop_target))
            .on_drop(move |dragged: &DraggedTab, _, cx| {
                SettingsStore::update_profile(cx, |profile| {
                    profile.move_into_folder(&dragged.path, &dropped_into, None)
                });
            })
    });

    div().absolute().left_0().top_full().child(
        deferred(
            anchored()
                .snap_to_window_with_margin(px(PANEL_MARGIN))
                .child(
                    v_flex()
                        .id("folder-panel")
                        .occlude()
                        .w(px(FOLDER_PANEL_WIDTH))
                        .mt_1()
                        .p_1()
                        .gap_px()
                        .rounded_md()
                        .border_1()
                        .border_color(palette.separator)
                        .bg(palette.raised)
                        .shadow_md()
                        .on_mouse_down_out(move |_, window, cx| {
                            dismiss_folder_panel(&dismissed, window, cx)
                        })
                        .children(entries)
                        .children(empty)
                        .child(div().my_1().h_px().bg(palette.separator))
                        .children(actions)
                        .test_support(),
                ),
        )
        .with_priority(1),
    )
}

fn folder_row(
    id: impl Into<gpui_kit::ElementId>,
    palette: &Palette,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let hover = palette.hover;
    h_flex()
        .id(id)
        .h(px(FOLDER_ROW_HEIGHT))
        .px_2()
        .gap_2()
        .rounded_sm()
        .cursor_pointer()
        .text_base()
        .text_color(palette.text)
        .hover(move |row| row.bg(hover))
}

fn folder_entry(
    folder: &Rc<str>,
    position: usize,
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
    let activated = path.clone();
    let dropped_before = path.clone();
    let folder = folder.clone();

    folder_row(("folder-entry", position), palette)
        .when(active, |row| row.text_color(palette.text_strong))
        .child(Icon::new(IconName::FolderGit2).small())
        .child(div().flex_1().min_w_0().truncate().child(label))
        .when(active, |row| row.child(Icon::new(IconName::Check).xsmall()))
        .on_click(move |_, window, cx| {
            close_folder_panel(window, cx);
            activate(Some(&activated), cx);
        })
        .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
        .drag_over::<DraggedTab>(move |style, _, _, _| style.bg(drop_target))
        .on_drop(move |dragged: &DraggedTab, _, cx| {
            SettingsStore::update_profile(cx, |profile| {
                profile.move_into_folder(&dragged.path, &folder, Some(&dropped_before))
            });
        })
        .test_support()
}

fn folder_action_row(
    position: usize,
    action: FolderAction,
    palette: &Palette,
) -> impl IntoElement + use<> {
    let run = action.run;
    folder_row(("folder-action", position), palette)
        .text_sm()
        .child(action.label)
        .on_click(move |_, window, cx| {
            close_folder_panel(window, cx);
            run(window, cx);
        })
}

type FolderCommand = Rc<dyn Fn(&mut Window, &mut App)>;

struct FolderAction {
    label: SharedString,
    run: FolderCommand,
}

impl FolderAction {
    fn new(label: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            label: label.into(),
            run: Rc::new(run),
        }
    }
}

fn folder_actions(
    folder: &str,
    repositories: &[PathBuf],
    active: Option<&Path>,
) -> Vec<FolderAction> {
    let mut actions = Vec::new();
    if let Some(active) = active {
        let removed = active.to_path_buf();
        actions.push(FolderAction::new(
            format!("Move {} out of the folder", repository_label(active)),
            move |_, cx| {
                let removed = removed.clone();
                SettingsStore::update_profile(cx, |profile| profile.remove_from_folder(&removed));
            },
        ));
    }
    let renamed = folder.to_string();
    actions.push(FolderAction::new("Rename folder...", move |window, cx| {
        open_rename_folder_prompt(renamed.clone(), window, cx)
    }));
    let folder = folder.to_string();
    if repositories.is_empty() {
        actions.push(FolderAction::new("Delete folder", move |_, cx| {
            let folder = folder.clone();
            SettingsStore::update_profile(cx, |profile| profile.delete_folder(&folder));
        }));
        return actions;
    }
    let ungrouped = folder.clone();
    actions.push(FolderAction::new("Ungroup folder", move |_, cx| {
        let folder = ungrouped.clone();
        SettingsStore::update_profile(cx, |profile| profile.ungroup_folder(&folder));
    }));
    actions.push(FolderAction::new("Close folder", move |_, cx| {
        let folder = folder.clone();
        SettingsStore::update_profile(cx, |profile| profile.close_folder(&folder));
    }));
    actions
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
    if !repositories.is_empty() {
        menu = menu.separator();
    }
    for action in folder_actions(folder, repositories, active) {
        let run = action.run;
        menu = menu
            .item(PopupMenuItem::new(action.label).on_click(move |_, window, cx| run(window, cx)));
    }
    menu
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
        AnyWindowHandle, AppContext, Context, ElementId, IntoElement, MouseButton, ParentElement,
        Pixels, Point, Render, Role, ScrollHandle, Styled, TestAppContext, Window, WindowOptions,
        div, point, px,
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

    fn settings_with_folder() -> Settings {
        let mut settings = settings_with_tabs(&["/work/alpha"], "/work/alpha");
        settings.profiles[0].tabs.push(TabEntry::Folder {
            name: "Client".into(),
            repositories: vec!["/work/beta".into(), "/work/gamma".into()],
        });
        settings
    }

    fn open_strip(settings: Settings, cx: &mut TestAppContext) -> AnyWindowHandle {
        let (handle, _) = cx.update(|cx| {
            ui::init(cx);
            theme::init(cx);
            SettingsStore::keep_in_memory(settings, cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Strip)).unwrap()
        });
        cx.run_until_parked();
        handle
    }

    fn layout(cx: &mut TestAppContext) -> Vec<String> {
        cx.update(|cx| {
            SettingsStore::active_profile(cx)
                .unwrap()
                .tabs
                .iter()
                .map(|entry| match entry {
                    TabEntry::Repository { path } => path.display().to_string(),
                    TabEntry::Folder { name, repositories } => {
                        let inside: Vec<_> = repositories
                            .iter()
                            .map(|path| path.display().to_string())
                            .collect();
                        format!("{name}[{}]", inside.join(","))
                    }
                })
                .collect()
        })
    }

    fn center_of(handle: AnyWindowHandle, id: ElementId, cx: &mut TestAppContext) -> Point<Pixels> {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.find(id).bounds().center()
        })
        .unwrap()
    }

    fn drag(handle: AnyWindowHandle, from: Point<Pixels>, to: ElementId, cx: &mut TestAppContext) {
        cx.update_window(handle, |_, window, cx| {
            window.pointer_down(from, MouseButton::Left, cx);
            window.render_frame(cx);
            window.pointer_move(from + point(px(12.), px(4.)), Some(MouseButton::Left), cx);
            window.render_frame(cx);
        })
        .unwrap();
        let target = center_of(handle, to, cx);
        cx.update_window(handle, |_, window, cx| {
            window.pointer_move(target, Some(MouseButton::Left), cx);
            window.render_frame(cx);
            window.pointer_move(target, Some(MouseButton::Left), cx);
            window.render_frame(cx);
            window.pointer_up(target, MouseButton::Left, cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn click(handle: AnyWindowHandle, at: Point<Pixels>, cx: &mut TestAppContext) {
        cx.update_window(handle, |_, window, cx| {
            window.pointer_down(at, MouseButton::Left, cx);
            window.pointer_up(at, MouseButton::Left, cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn panel_is_open(handle: AnyWindowHandle, cx: &mut TestAppContext) -> bool {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.try_find("folder-panel").is_some()
        })
        .unwrap()
    }

    #[gpui_kit::test]
    fn the_blank_area_of_the_tab_bar_offers_a_new_folder(cx: &mut TestAppContext) {
        let handle = open_strip(settings_with_tabs(&["/work/alpha"], "/work/alpha"), cx);
        let blank = center_of(handle, "tab-bar-end".into(), cx);
        cx.update_window(handle, |_, window, cx| {
            window.pointer_down(blank, MouseButton::Right, cx);
            window.pointer_up(blank, MouseButton::Right, cx);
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

        assert_eq!(labels, ["New tab", "New folder..."]);
    }

    #[gpui_kit::test]
    fn a_folder_opens_on_click_and_closes_on_a_second_click(cx: &mut TestAppContext) {
        let handle = open_strip(settings_with_folder(), cx);
        let folder = center_of(handle, ("folder-tab", 1_usize).into(), cx);

        click(handle, folder, cx);
        assert!(panel_is_open(handle, cx));

        click(handle, folder, cx);
        assert!(!panel_is_open(handle, cx));
    }

    #[gpui_kit::test]
    fn a_repository_is_dragged_out_of_an_open_folder(cx: &mut TestAppContext) {
        let handle = open_strip(settings_with_folder(), cx);
        let folder = center_of(handle, ("folder-tab", 1_usize).into(), cx);
        click(handle, folder, cx);
        let entry = center_of(handle, ("folder-entry", 0_usize).into(), cx);

        drag(handle, entry, "tab-bar-end".into(), cx);

        assert_eq!(
            layout(cx),
            ["/work/alpha", "Client[/work/gamma]", "/work/beta"]
        );
        assert!(!panel_is_open(handle, cx));
    }

    #[gpui_kit::test]
    fn a_repository_dragged_over_a_folder_opens_it_and_drops_at_a_chosen_place(
        cx: &mut TestAppContext,
    ) {
        let handle = open_strip(settings_with_folder(), cx);
        let tab = center_of(handle, ("repository-tab", 0_usize).into(), cx);
        let folder = center_of(handle, ("folder-tab", 1_usize).into(), cx);
        cx.update_window(handle, |_, window, cx| {
            window.pointer_down(tab, MouseButton::Left, cx);
            window.render_frame(cx);
            window.pointer_move(tab + point(px(12.), px(4.)), Some(MouseButton::Left), cx);
            window.render_frame(cx);
            window.pointer_move(folder, Some(MouseButton::Left), cx);
            window.render_frame(cx);
        })
        .unwrap();
        assert!(panel_is_open(handle, cx));
        let gamma = center_of(handle, ("folder-entry", 1_usize).into(), cx);
        cx.update_window(handle, |_, window, cx| {
            window.pointer_move(gamma, Some(MouseButton::Left), cx);
            window.render_frame(cx);
            window.pointer_up(gamma, MouseButton::Left, cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();

        assert_eq!(layout(cx), ["Client[/work/beta,/work/alpha,/work/gamma]"]);
    }

    #[gpui_kit::test]
    fn a_folder_is_dragged_before_a_tab(cx: &mut TestAppContext) {
        let handle = open_strip(settings_with_folder(), cx);
        let folder = center_of(handle, ("folder-tab", 1_usize).into(), cx);

        drag(handle, folder, ("repository-tab", 0_usize).into(), cx);

        assert_eq!(
            layout(cx),
            ["Client[/work/beta,/work/gamma]", "/work/alpha"]
        );
        assert!(!panel_is_open(handle, cx));
    }
}
