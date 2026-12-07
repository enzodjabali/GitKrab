use std::collections::HashSet;
use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Sizable, Size, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    Window, div, px,
};

use crate::git::{ChangeKind, ConflictSide, FileChange, Head, WorkingStatus, is_folder_entry};
use crate::theme::Palette;
use crate::ui::clickable::Clickable;
use crate::ui::dialog::{destructive_footer, open_alert_dialog};
use crate::ui::repository::file_list::{FILE_ROW_HEIGHT, file_row, folder_row};
use crate::ui::repository::file_rows::{FileListMode, FileRow, build_file_rows};
use crate::ui::repository::fold::FoldingList;
use crate::ui::repository::menus::{file_view_items, folder_items};
use crate::ui::repository::store::{DiffSource, RepositoryStore, Selection, StoreEvent};
use crate::ui::segmented::SegmentedControl;
use crate::ui::spinner::SpinnerLabel;

const ROW_GROUP: &str = "change-row";
const DESCRIPTION_HEIGHT: f32 = 96.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Area {
    Unstaged,
    Staged,
}

impl Area {
    fn source(&self) -> DiffSource {
        match self {
            Area::Unstaged => DiffSource::Unstaged,
            Area::Staged => DiffSource::Staged,
        }
    }
}

pub struct ChangesPanel {
    store: Entity<RepositoryStore>,
    mode: FileListMode,
    unstaged_collapsed: HashSet<String>,
    staged_collapsed: HashSet<String>,
    unstaged: FoldingList<FileRow>,
    staged: FoldingList<FileRow>,
    listed_revision: Option<usize>,
    summary: Entity<InputState>,
    description: Entity<TextareaState>,
    amended_head: Option<String>,
    draft: Option<(String, String)>,
    loading_head_message: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ChangesPanel {
    pub fn new(
        store: Entity<RepositoryStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let summary = cx.new(|cx| InputState::new(window, cx).placeholder("Summary"));
        let description = cx.new(|cx| TextareaState::new(window, cx).placeholder("Description"));
        let subscriptions = vec![
            cx.observe_in(&store, window, |panel, _, window, cx| {
                panel.leave_amending_when_head_moves(window, cx);
                panel.follow_store(cx);
            }),
            cx.subscribe_in(&store, window, Self::on_store_event),
            cx.subscribe_in(&summary, window, Self::on_summary_event),
            cx.subscribe_in(&description, window, Self::on_description_event),
        ];
        let mut panel = Self {
            store,
            mode: FileListMode::default(),
            unstaged_collapsed: HashSet::new(),
            staged_collapsed: HashSet::new(),
            unstaged: FoldingList::new(FILE_ROW_HEIGHT),
            staged: FoldingList::new(FILE_ROW_HEIGHT),
            listed_revision: None,
            summary,
            description,
            amended_head: None,
            draft: None,
            loading_head_message: None,
            _subscriptions: subscriptions,
        };
        panel.follow_store(cx);
        panel
    }

    fn follow_store(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let revision = store.snapshot_revisions().status;
        let shown = *store.selection() == Selection::WorkingTree;
        if shown && self.listed_revision != Some(revision) {
            self.listed_revision = Some(revision);
            self.rebuild(cx);
        }
        cx.notify();
    }

    fn listed_rows(&self, area: Area, cx: &App) -> Vec<FileRow> {
        let status = &self.store.read(cx).snapshot().status;
        match area {
            Area::Unstaged => {
                let mut unstaged = status.conflicted.clone();
                unstaged.extend(status.unstaged.iter().cloned());
                build_file_rows(&unstaged, self.mode, &self.unstaged_collapsed)
            }
            Area::Staged => build_file_rows(&status.staged, self.mode, &self.staged_collapsed),
        }
    }

    fn list(&self, area: Area) -> &FoldingList<FileRow> {
        match area {
            Area::Unstaged => &self.unstaged,
            Area::Staged => &self.staged,
        }
    }

    fn list_mut(&mut self, area: Area) -> &mut FoldingList<FileRow> {
        match area {
            Area::Unstaged => &mut self.unstaged,
            Area::Staged => &mut self.staged,
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let unstaged = self.listed_rows(Area::Unstaged, cx);
        let staged = self.listed_rows(Area::Staged, cx);
        self.unstaged.set_rows(unstaged);
        self.staged.set_rows(staged);
        cx.notify();
    }

    fn on_store_event(
        &mut self,
        _store: &Entity<RepositoryStore>,
        event: &StoreEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            StoreEvent::Committed => {
                self.amended_head = None;
                self.draft = None;
                self.loading_head_message = None;
                self.set_message("", "", window, cx);
            }
            StoreEvent::SummaryChanged => {
                let summary = self.store.read(cx).commit_summary().to_string();
                if self.summary.read(cx).value() != summary {
                    self.summary
                        .update(cx, |input, cx| input.set_value(summary, window, cx));
                    cx.notify();
                }
            }
            StoreEvent::CommitRequested => {
                let staged = self.staged_count(cx);
                if commits_on_enter(staged, self.amending()) {
                    self.commit(cx);
                }
            }
            _ => {}
        }
    }

    fn on_summary_event(
        &mut self,
        _input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::PressEnter {
                secondary: true, ..
            } => self.commit(cx),
            InputEvent::PressEnter { .. } => {
                self.description.focus_handle(cx).focus(window, cx);
            }
            InputEvent::Change => {
                let summary = self.summary.read(cx).value().to_string();
                self.store
                    .update(cx, |store, cx| store.set_commit_summary(summary, cx));
                cx.notify();
            }
            _ => {}
        }
    }

    fn on_description_event(
        &mut self,
        _input: &Entity<TextareaState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(
            event,
            InputEvent::PressEnter {
                secondary: true,
                ..
            }
        ) {
            self.commit(cx);
        }
    }

    fn set_message(
        &mut self,
        summary: &str,
        description: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let summary = summary.to_string();
        let description = description.to_string();
        self.store.update(cx, |store, cx| {
            store.set_commit_summary(summary.clone(), cx)
        });
        self.summary
            .update(cx, |input, cx| input.set_value(summary, window, cx));
        self.description
            .update(cx, |input, cx| input.set_value(description, window, cx));
        cx.notify();
    }

    fn amending(&self) -> bool {
        self.amended_head.is_some()
    }

    fn set_amending(&mut self, amending: bool, window: &mut Window, cx: &mut Context<Self>) {
        if amending == self.amending() {
            return;
        }
        if amending {
            let store = self.store.read(cx);
            let Some(head) = store.snapshot().head_id.clone() else {
                return;
            };
            let loaded = store
                .find_commit(&head)
                .map(|commit| loaded_message(&commit.summary, &commit.body));
            self.amended_head = Some(head);
            self.draft = Some((
                self.summary.read(cx).value().to_string(),
                self.description.read(cx).value().to_string(),
            ));
            match loaded {
                Some((summary, description)) => {
                    self.set_message(&summary, &description, window, cx);
                }
                None => self.load_head_message(window, cx),
            }
        } else {
            self.amended_head = None;
            self.loading_head_message = None;
            if let Some((summary, description)) = self.draft.take() {
                self.set_message(&summary, &description, window, cx);
            }
        }
    }

    fn load_head_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let repository = self.store.read(cx).repository().clone();
        self.loading_head_message = Some(cx.spawn_in(window, async move |panel, cx| {
            let message = cx
                .background_spawn(async move { repository.head_message() })
                .await
                .unwrap_or_default();
            panel
                .update_in(cx, |panel, window, cx| {
                    panel.loading_head_message = None;
                    if panel.shows_draft(cx) {
                        let (summary, description) = split_message(&message);
                        panel.set_message(summary, description, window, cx);
                    }
                })
                .ok();
        }));
    }

    fn shows_draft(&self, cx: &App) -> bool {
        self.draft.as_ref().is_some_and(|(summary, description)| {
            self.summary.read(cx).value() == *summary
                && self.description.read(cx).value() == *description
        })
    }

    fn leave_amending_when_head_moves(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let head_moved = self.amending()
            && self.amended_head.as_deref() != self.store.read(cx).snapshot().head_id.as_deref();
        if head_moved {
            self.set_amending(false, window, cx);
        }
    }

    fn set_mode(&mut self, mode: FileListMode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.rebuild(cx);
    }

    fn toggle_folder(&mut self, area: Area, path: &str, cx: &mut Context<Self>) {
        let collapsed = match area {
            Area::Unstaged => &mut self.unstaged_collapsed,
            Area::Staged => &mut self.staged_collapsed,
        };
        if !collapsed.remove(path) {
            collapsed.insert(path.to_string());
        }
        let rows = self.listed_rows(area, cx);
        self.list_mut(area).toggle_rows(path, rows, cx);
        cx.notify();
    }

    fn staged_count(&self, cx: &Context<Self>) -> usize {
        self.store.read(cx).snapshot().status.staged.len()
    }

    fn unstaged_count(&self, cx: &Context<Self>) -> usize {
        let status = &self.store.read(cx).snapshot().status;
        status.unstaged.len() + status.conflicted.len()
    }

    fn can_amend(&self, cx: &Context<Self>) -> bool {
        self.store.read(cx).snapshot().head_id.is_some()
    }

    fn can_commit(&self, cx: &Context<Self>) -> bool {
        let store = self.store.read(cx);
        let (_, possible) = commit_label(&store.snapshot().status, self.amending());
        possible && store.activity().is_none() && !store.commit_summary().trim().is_empty()
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        if !self.can_commit(cx) {
            return;
        }
        let summary = self.store.read(cx).commit_summary().trim().to_string();
        let description = self.description.read(cx).value().trim().to_string();
        let message = if description.is_empty() {
            summary
        } else {
            format!("{summary}\n\n{description}")
        };
        let amended = self.amended_head.clone();
        let stage_everything = amended.is_none() && self.staged_count(cx) == 0;
        self.store.update(cx, |store, cx| {
            store.commit(message, amended, stage_everything, cx)
        });
    }

    fn render_rows(&self, area: Area, range: Range<usize>, cx: &Context<Self>) -> Vec<AnyElement> {
        let palette = Palette::of(cx);
        let list = self.list(area);
        let opened = self
            .store
            .read(cx)
            .opened_diff()
            .map(|opened| (opened.change.path.clone(), opened.source.clone()));
        let (action_label, id_prefix) = match area {
            Area::Unstaged => ("Stage", "unstaged"),
            Area::Staged => ("Unstage", "staged"),
        };
        list.render_items(range, |index, row| {
            let id = SharedString::from(format!("{id_prefix}-{index}"));
            let button_id = SharedString::from(format!("{id_prefix}-action-{index}"));
            match row {
                FileRow::Folder {
                    path,
                    label,
                    depth,
                    expanded,
                } => {
                    let toggled = path.clone();
                    let paths = vec![path.trim_end_matches('/').to_string()];
                    let store = self.store.clone();
                    let menu_store = self.store.clone();
                    let menu_path = path.clone();
                    let openness = list.openness_of(path, *expanded);
                    folder_row(id, label, *depth, *expanded, openness, &palette)
                        .group(ROW_GROUP)
                        .child(row_action(button_id, action_label, move |_, cx| {
                            let paths = paths.clone();
                            store.update(cx, |store, cx| match area {
                                Area::Unstaged => store.stage(paths, cx),
                                Area::Staged => store.unstage(paths, cx),
                            });
                        }))
                        .on_click(cx.listener(move |panel, _, _, cx| {
                            panel.toggle_folder(area, &toggled, cx)
                        }))
                        .context_menu(move |menu, _, _| folder_items(menu, &menu_store, &menu_path))
                        .into_any_element()
                }
                FileRow::File {
                    change,
                    depth,
                    with_directory,
                } => {
                    let source = if change.kind == ChangeKind::Conflicted {
                        DiffSource::Conflict
                    } else {
                        area.source()
                    };
                    let selected = opened.as_ref().is_some_and(|(path, opened_source)| {
                        path == &change.path && opened_source == &source
                    });
                    let store = self.store.clone();
                    let action_store = self.store.clone();
                    let menu_store = self.store.clone();
                    let opened_change = change.clone();
                    let action_path = change.path.clone();
                    let menu_change = change.clone();
                    file_row(id, change, *depth, *with_directory, selected, &palette)
                        .group(ROW_GROUP)
                        .child(row_action(button_id, action_label, move |_, cx| {
                            let paths = vec![action_path.clone()];
                            action_store.update(cx, |store, cx| match area {
                                Area::Unstaged => store.stage(paths, cx),
                                Area::Staged => store.unstage(paths, cx),
                            });
                        }))
                        .on_click(move |_, _, cx| {
                            let change = opened_change.clone();
                            let source = source.clone();
                            store.update(cx, |store, cx| store.open_diff(change, source, cx));
                        })
                        .context_menu(move |menu, _, _| {
                            file_menu(menu, area, &menu_change, &menu_store)
                        })
                        .into_any_element()
                }
            }
        })
    }

    fn render_header(&self, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let store = self.store.read(cx);
        let count = store.snapshot().status.change_count();
        let branch = store
            .snapshot()
            .head
            .as_ref()
            .and_then(Head::branch_name)
            .unwrap_or("a detached HEAD")
            .to_string();
        let discard_store = self.store.clone();
        h_flex()
            .h(px(32.))
            .flex_shrink_0()
            .px_3()
            .gap_1()
            .bg(palette.raised)
            .border_b_1()
            .border_color(palette.separator)
            .text_sm()
            .text_color(palette.text_muted)
            .child(match count {
                1 => "1 file change on".to_string(),
                count => format!("{count} file changes on"),
            })
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .font_semibold()
                    .text_color(palette.text_strong)
                    .child(branch),
            )
            .child(
                Button::new("discard-all")
                    .custom(palette.danger_button(cx))
                    .when(count > 0, |button| button.bg(palette.danger))
                    .small()
                    .icon(IconName::Trash)
                    .tooltip("Discard all changes")
                    .clickable_when(count > 0)
                    .on_click(move |_, window, cx| {
                        confirm_discard_all(discard_store.clone(), window, cx)
                    }),
            )
    }

    fn render_section(&self, area: Area, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let (title, count, button, list_id) = match area {
            Area::Unstaged => (
                "Unstaged Files",
                self.unstaged_count(cx),
                "Stage all changes",
                "unstaged-files",
            ),
            Area::Staged => (
                "Staged Files",
                self.staged_count(cx),
                "Unstage all changes",
                "staged-files",
            ),
        };
        let list = self.list(area);
        let colors = match area {
            Area::Unstaged => palette.stage,
            Area::Staged => palette.unstage,
        };
        let store = self.store.clone();
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                h_flex()
                    .h(px(34.))
                    .flex_shrink_0()
                    .px_3()
                    .gap_2()
                    .bg(palette.panel_header)
                    .border_y_1()
                    .border_color(palette.separator)
                    .text_sm()
                    .text_color(palette.text)
                    .child(div().flex_1().child(format!("{title} ({count})")))
                    .child(
                        Button::new(button)
                            .small()
                            .outline()
                            .custom(colors.button(cx))
                            .when(count > 0, |button| {
                                button.bg(colors.fill).border_color(colors.border)
                            })
                            .label(button)
                            .clickable_when(count > 0)
                            .on_click(move |_, _, cx| {
                                store.update(cx, |store, cx| match area {
                                    Area::Unstaged => store.stage_all(cx),
                                    Area::Staged => store.unstage_all(cx),
                                });
                            }),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .bg(palette.panel)
                    .child(
                        list.virtual_list(cx.entity(), list_id, move |panel, range, _, cx| {
                            panel.render_rows(area, range, cx)
                        }),
                    )
                    .vertical_scrollbar(list.scroll_handle()),
            )
    }

    fn render_commit_box(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let store = self.store.read(cx);
        let (label, _) = commit_label(&store.snapshot().status, self.amending());
        let busy = store.activity().is_some();
        v_flex()
            .flex_shrink_0()
            .p_3()
            .gap_2()
            .bg(palette.panel_header)
            .border_t_1()
            .border_color(palette.separator)
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(palette.text_strong)
                            .child("Commit"),
                    )
                    .child(
                        Checkbox::new("amend")
                            .label("Amend")
                            .checked(self.amending())
                            .clickable_when(self.can_amend(cx))
                            .on_click(cx.listener(|panel, checked: &bool, window, cx| {
                                panel.set_amending(*checked, window, cx);
                            })),
                    ),
            )
            .child(Input::new(&self.summary))
            .child(Textarea::new(&self.description).h(px(DESCRIPTION_HEIGHT)))
            .child(
                Button::new("commit")
                    .primary()
                    .label_spinning(label, busy, Size::Medium)
                    .clickable_when(self.can_commit(cx))
                    .on_click(cx.listener(|panel, _, _, cx| panel.commit(cx))),
            )
    }
}

impl Render for ChangesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.unstaged.advance(window, cx);
        self.staged.advance(window, cx);
        let palette = Palette::of(cx);
        let mode = self.mode;
        v_flex()
            .size_full()
            .bg(palette.panel_header)
            .child(self.render_header(cx))
            .child(
                h_flex().flex_shrink_0().px_3().py_2().justify_end().child(
                    SegmentedControl::new()
                        .segment(
                            "changes-path-mode",
                            IconName::List,
                            "Path",
                            mode == FileListMode::Path,
                            cx.listener(|panel, _, _, cx| panel.set_mode(FileListMode::Path, cx)),
                        )
                        .segment(
                            "changes-tree-mode",
                            IconName::ListTree,
                            "Tree",
                            mode == FileListMode::Tree,
                            cx.listener(|panel, _, _, cx| panel.set_mode(FileListMode::Tree, cx)),
                        ),
                ),
            )
            .child(self.render_section(Area::Unstaged, cx))
            .child(self.render_section(Area::Staged, cx))
            .child(self.render_commit_box(cx))
    }
}

fn commit_label(status: &WorkingStatus, amending: bool) -> (SharedString, bool) {
    let staged = status.staged.len();
    if !status.conflicted.is_empty() {
        ("Resolve conflicts to commit".into(), false)
    } else if amending {
        ("Amend previous commit".into(), true)
    } else if staged == 1 {
        ("Commit changes to 1 file".into(), true)
    } else if staged > 1 {
        (format!("Commit changes to {staged} files").into(), true)
    } else if !status.unstaged.is_empty() {
        ("Stage all changes and commit".into(), true)
    } else {
        ("Nothing to commit".into(), false)
    }
}

fn commits_on_enter(staged: usize, amending: bool) -> bool {
    staged > 0 || amending
}

fn loaded_message(summary: &str, body: &str) -> (String, String) {
    (summary.trim().to_string(), body.trim().to_string())
}

fn split_message(message: &str) -> (&str, &str) {
    match message.split_once('\n') {
        Some((summary, description)) => (summary.trim(), description.trim()),
        None => (message.trim(), ""),
    }
}

fn row_action(
    id: SharedString,
    label: &'static str,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .invisible()
        .group_hover(ROW_GROUP, |action| action.visible())
        .child(
            Button::new(id)
                .cursor_pointer()
                .small()
                .outline()
                .label(label)
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    on_click(window, cx);
                }),
        )
}

fn file_menu(
    menu: PopupMenu,
    area: Area,
    change: &FileChange,
    store: &Entity<RepositoryStore>,
) -> PopupMenu {
    let path = change.path.clone();
    let menu = match area {
        Area::Unstaged => {
            let stage_store = store.clone();
            let discard_store = store.clone();
            let ignore_store = store.clone();
            let staged = path.clone();
            let discarded = change.clone();
            let ignored = path.clone();
            let conflicted = change.kind == ChangeKind::Conflicted;
            let stage_label = if conflicted {
                "Mark as resolved"
            } else {
                "Stage"
            };
            let current_store = store.clone();
            let incoming_store = store.clone();
            let current_path = path.clone();
            let incoming_path = path.clone();
            menu.when(conflicted, |menu| {
                menu.item(PopupMenuItem::new("Take the current changes").on_click(
                    move |_, _, cx| {
                        let path = current_path.clone();
                        current_store.update(cx, |store, cx| {
                            store.take_side(path, ConflictSide::Current, cx)
                        });
                    },
                ))
                .item(
                    PopupMenuItem::new("Take the incoming changes").on_click(move |_, _, cx| {
                        let path = incoming_path.clone();
                        incoming_store.update(cx, |store, cx| {
                            store.take_side(path, ConflictSide::Incoming, cx)
                        });
                    }),
                )
                .separator()
            })
            .item(PopupMenuItem::new(stage_label).on_click(move |_, _, cx| {
                let paths = vec![staged.clone()];
                stage_store.update(cx, |store, cx| store.stage(paths, cx));
            }))
            .item(
                PopupMenuItem::new("Discard changes").on_click(move |_, window, cx| {
                    confirm_discard(discard_store.clone(), discarded.clone(), window, cx)
                }),
            )
            .when(change.kind == ChangeKind::Untracked, |menu| {
                menu.item(PopupMenuItem::new("Ignore").on_click(move |_, _, cx| {
                    let path = ignored.clone();
                    ignore_store.update(cx, |store, cx| store.ignore(path, cx));
                }))
            })
        }
        Area::Staged => {
            let unstage_store = store.clone();
            let unstaged = path.clone();
            menu.item(PopupMenuItem::new("Unstage").on_click(move |_, _, cx| {
                let paths = vec![unstaged.clone()];
                unstage_store.update(cx, |store, cx| store.unstage(paths, cx));
            }))
        }
    };
    file_view_items(menu.separator(), store, change, &area.source())
}

fn permanence_note(store: &Entity<RepositoryStore>, cx: &App) -> &'static str {
    if store.read(cx).snapshot().head_id.is_none() {
        " This repository has no commit yet, so this cannot be undone."
    } else {
        ""
    }
}

fn nested_repository_note<'a>(
    store: &Entity<RepositoryStore>,
    changes: impl IntoIterator<Item = &'a FileChange>,
    cx: &App,
) -> String {
    if store.read(cx).snapshot().head_id.is_none() {
        return String::new();
    }
    let folders: Vec<&str> = changes
        .into_iter()
        .filter(|change| change.kind == ChangeKind::Untracked && is_folder_entry(&change.path))
        .map(|change| change.path.as_str())
        .collect();
    match folders.as_slice() {
        [] => String::new(),
        [folder] => format!(" {folder} holds a repository of its own and is deleted for good."),
        folders => format!(
            " {} hold repositories of their own and are deleted for good.",
            folders.join(", ")
        ),
    }
}

fn confirm_discard(
    store: Entity<RepositoryStore>,
    change: FileChange,
    window: &mut Window,
    cx: &mut App,
) {
    let note = format!(
        "{}{}",
        permanence_note(&store, cx),
        nested_repository_note(&store, [&change], cx)
    );
    open_alert_dialog(window, cx, move |alert, _, _| {
        let store = store.clone();
        let change = change.clone();
        alert
            .title("Discard changes")
            .description(format!(
                "Discard the changes made to {}?{note}",
                change.path
            ))
            .footer(destructive_footer("Discard"))
            .on_ok(move |_, _, cx| {
                let changes = vec![change.clone()];
                store.update(cx, |store, cx| store.discard(changes, cx));
                true
            })
    });
}

fn confirm_discard_all(store: Entity<RepositoryStore>, window: &mut Window, cx: &mut App) {
    let unstaged = store.read(cx).snapshot().status.unstaged.clone();
    let note = format!(
        "{}{}",
        permanence_note(&store, cx),
        nested_repository_note(&store, &unstaged, cx)
    );
    open_alert_dialog(window, cx, move |alert, _, _| {
        let store = store.clone();
        alert
            .title("Discard all changes")
            .description(format!(
                "Discard every change in the working directory, staged or not?{note}"
            ))
            .footer(destructive_footer("Discard all"))
            .on_ok(move |_, _, cx| {
                store.update(cx, |store, cx| store.discard_all(cx));
                true
            })
    });
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui_kit::{
        AnyWindowHandle, Modifiers, Pixels, Point, TestAppContext, VisualTestContext,
        WindowOptions, point,
    };

    use super::*;
    use crate::git::SharedStrings;
    use crate::git::test_support::TestRepository;
    use crate::settings::{Settings, SettingsStore};
    use crate::{theme, ui};

    fn open_panel(
        test: &TestRepository,
        cx: &mut TestAppContext,
    ) -> (
        AnyWindowHandle,
        Entity<RepositoryStore>,
        Entity<ChangesPanel>,
    ) {
        cx.update(|cx| {
            ui::init(cx);
            theme::init(cx);
            SettingsStore::keep_in_memory(Settings::default(), cx);
            let store = cx.new(|cx| RepositoryStore::new(test.repository.clone(), cx));
            let shown = store.clone();
            let (handle, panel) =
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| ChangesPanel::new(shown, window, cx))
                })
                .unwrap();
            (handle, store, panel)
        })
    }

    fn open_tree(
        cx: &mut TestAppContext,
    ) -> (
        TestRepository,
        AnyWindowHandle,
        Entity<RepositoryStore>,
        Entity<ChangesPanel>,
    ) {
        let test = TestRepository::new();
        test.commit_file("src/one.txt", "1\n", "First");
        test.commit_file("src/two.txt", "2\n", "Second");
        test.commit_file("docs/guide.md", "g\n", "Third");
        test.write("src/one.txt", "one\n");
        test.write("src/two.txt", "two\n");
        test.write("docs/guide.md", "guide\n");
        test.git(&["add", "docs/guide.md"]);
        let (handle, store, panel) = open_panel(&test, cx);
        store.update(cx, |store, cx| store.select(Selection::WorkingTree, cx));
        panel.update(cx, |panel, cx| panel.set_mode(FileListMode::Tree, cx));
        cx.run_until_parked();
        draw(handle, cx);
        (test, handle, store, panel)
    }

    fn draw(handle: AnyWindowHandle, cx: &mut TestAppContext) {
        cx.update_window(handle, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
    }

    fn wait(milliseconds: u64, handle: AnyWindowHandle, cx: &mut TestAppContext) {
        cx.executor()
            .advance_clock(Duration::from_millis(milliseconds));
        draw(handle, cx);
    }

    fn rows(panel: &Entity<ChangesPanel>, area: Area, cx: &TestAppContext) -> usize {
        cx.read(|cx| panel.read(cx).list(area).rows().len())
    }

    fn openness(panel: &Entity<ChangesPanel>, area: Area, cx: &TestAppContext) -> Option<f32> {
        cx.read(|cx| panel.read(cx).list(area).openness())
    }

    fn opened_path(store: &Entity<RepositoryStore>, cx: &TestAppContext) -> Option<String> {
        cx.read(|cx| {
            store
                .read(cx)
                .opened_diff()
                .map(|opened| opened.change.path.clone())
        })
    }

    #[gpui_kit::test]
    fn a_folded_folder_keeps_its_files_on_screen_until_the_fold_ends(cx: &mut TestAppContext) {
        let (_test, handle, _store, panel) = open_tree(cx);
        assert_eq!(rows(&panel, Area::Unstaged, cx), 3);
        assert_eq!(rows(&panel, Area::Staged, cx), 2);

        panel.update(cx, |panel, cx| {
            panel.toggle_folder(Area::Unstaged, "src/", cx)
        });
        assert_eq!(rows(&panel, Area::Unstaged, cx), 1);
        assert_eq!(openness(&panel, Area::Unstaged, cx), Some(1.));
        assert_eq!(cx.read(|cx| panel.read(cx).unstaged.item_count()), 2);
        assert_eq!(openness(&panel, Area::Staged, cx), None);

        wait(75, handle, cx);
        assert!(
            openness(&panel, Area::Unstaged, cx)
                .is_some_and(|openness| openness > 0. && openness < 1.)
        );

        wait(100, handle, cx);
        assert_eq!(openness(&panel, Area::Unstaged, cx), None);
        assert_eq!(rows(&panel, Area::Unstaged, cx), 1);
        assert_eq!(rows(&panel, Area::Staged, cx), 2);
    }

    #[gpui_kit::test]
    fn files_folding_away_ignore_the_pointer_and_unfolding_ones_open_their_diff(
        cx: &mut TestAppContext,
    ) {
        let (_test, handle, store, panel) = open_tree(cx);
        let list = cx.read(|cx| panel.read(cx).unstaged.scroll_handle().bounds());
        let row = |index: usize| -> Point<Pixels> {
            point(
                list.origin.x + px(60.),
                list.origin.y + px(FILE_ROW_HEIGHT * (index as f32 + 0.5)),
            )
        };
        let click = |index: usize, cx: &mut TestAppContext| {
            VisualTestContext::from_window(handle, cx)
                .simulate_click(row(index), Modifiers::none());
        };

        click(0, cx);
        assert!(cx.read(|cx| panel.read(cx).unstaged_collapsed.contains("src/")));
        wait(10, handle, cx);
        click(1, cx);
        assert_eq!(opened_path(&store, cx), None);

        wait(200, handle, cx);
        click(0, cx);
        assert!(cx.read(|cx| panel.read(cx).unstaged_collapsed.is_empty()));
        wait(150, handle, cx);
        assert!(openness(&panel, Area::Unstaged, cx).is_some());
        click(1, cx);
        assert_eq!(opened_path(&store, cx), Some("src/one.txt".to_string()));
    }

    #[gpui_kit::test]
    fn staging_midway_through_a_fold_ends_it_at_once_with_the_new_files(cx: &mut TestAppContext) {
        let (_test, handle, store, panel) = open_tree(cx);

        panel.update(cx, |panel, cx| {
            panel.toggle_folder(Area::Unstaged, "src/", cx)
        });
        wait(50, handle, cx);
        store.update(cx, |store, cx| store.stage(vec!["src".to_string()], cx));
        cx.run_until_parked();

        assert_eq!(openness(&panel, Area::Unstaged, cx), None);
        assert_eq!(rows(&panel, Area::Unstaged, cx), 0);
        assert_eq!(rows(&panel, Area::Staged, cx), 5);
    }

    #[gpui_kit::test]
    fn the_summary_field_and_the_commit_summary_follow_each_other(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        let (handle, store, panel) = open_panel(&test, cx);
        let field = cx.read(|cx| panel.read(cx).summary.clone());
        let summary =
            |cx: &mut TestAppContext| cx.read(|cx| store.read(cx).commit_summary().to_string());

        cx.update_window(handle, |_, window, cx| {
            field.update(cx, |field, cx| {
                field.set_value("Fix the parser", window, cx);
                cx.emit(InputEvent::Change);
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(summary(cx), "Fix the parser");

        store.update(cx, |store, cx| {
            store.set_commit_summary("Reword the parser".to_string(), cx)
        });
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| field.read(cx).value().to_string()),
            "Reword the parser"
        );

        store.update(cx, |_, cx| cx.emit(StoreEvent::Committed));
        cx.run_until_parked();
        assert_eq!(summary(cx), "");
        assert_eq!(cx.read(|cx| field.read(cx).value().to_string()), "");
    }

    #[test]
    fn enter_in_the_working_tree_field_never_stages_everything_by_itself() {
        assert!(commits_on_enter(2, false));
        assert!(commits_on_enter(0, true));
        assert!(!commits_on_enter(0, false));
    }

    fn change(path: &str, kind: ChangeKind) -> FileChange {
        FileChange {
            path: path.to_string(),
            old_path: None,
            kind,
        }
    }

    #[test]
    fn refuses_to_commit_until_the_conflicts_are_resolved() {
        let only_conflicts = WorkingStatus {
            conflicted: vec![change("conflict.txt", ChangeKind::Conflicted)],
            ..WorkingStatus::default()
        };
        let with_merged_files = WorkingStatus {
            staged: vec![change("merged.txt", ChangeKind::Modified)],
            ..only_conflicts.clone()
        };
        for status in [&only_conflicts, &with_merged_files] {
            for amending in [false, true] {
                assert_eq!(
                    commit_label(status, amending),
                    (SharedString::from("Resolve conflicts to commit"), false)
                );
            }
        }

        let resolved = WorkingStatus {
            staged: vec![
                change("conflict.txt", ChangeKind::Modified),
                change("merged.txt", ChangeKind::Modified),
            ],
            ..WorkingStatus::default()
        };
        assert_eq!(
            commit_label(&resolved, false),
            (SharedString::from("Commit changes to 2 files"), true)
        );
    }

    #[test]
    fn fills_the_loaded_message_like_the_message_read_from_git() {
        let test = TestRepository::new();
        for message in [
            "Summary",
            "Summary\n\nFirst line\nSecond line",
            "  Summary  \n\n\n  Indented body\n\nLast paragraph\n",
        ] {
            test.commit_file("a.txt", message, message);
            let head = test.repository.head_id().unwrap();
            let commits = test
                .repository
                .log(&[head], 0, 1, &mut SharedStrings::default())
                .unwrap();
            let read = test.repository.head_message().unwrap();
            let (summary, description) = split_message(&read);

            assert_eq!(
                loaded_message(&commits[0].summary, &commits[0].body),
                (summary.to_string(), description.to_string())
            );
        }
    }

    #[test]
    fn splits_a_message_into_summary_and_description() {
        assert_eq!(split_message("Summary"), ("Summary", ""));
        assert_eq!(
            split_message("Summary\n\nFirst line\nSecond line\n"),
            ("Summary", "First line\nSecond line")
        );
    }
}
