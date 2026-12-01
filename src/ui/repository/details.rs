use std::collections::HashSet;
use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AppContext, ClipboardItem, Context, Entity, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, UniformListScrollHandle, Window, div, px, uniform_list,
};

use crate::avatars::Forge;
use crate::git::{ChangeKind, Commit, FileChange, short_id};
use crate::theme::Palette;
use crate::time::local_date_time;
use crate::ui::avatar::Avatar;
use crate::ui::clickable::Clickable;
use crate::ui::repository::file_list::{change_color, change_icon, file_row, folder_row};
use crate::ui::repository::file_rows::{FileListMode, FileRow, build_file_rows};
use crate::ui::repository::menus::{file_view_items, folder_items};
use crate::ui::repository::store::{DiffSource, RepositoryStore, Selection};
use crate::ui::segmented::SegmentedControl;

const MESSAGE_MAX_HEIGHT: f32 = 220.;
const EDITOR_HEIGHT: f32 = 96.;

struct ListedFile {
    row: FileRow,
    source: DiffSource,
}

struct MessageEditor {
    commit: String,
    original: String,
    summary: Entity<InputState>,
    description: Entity<TextareaState>,
}

pub struct DetailsPanel {
    store: Entity<RepositoryStore>,
    mode: FileListMode,
    collapsed: HashSet<String>,
    files: Vec<ListedFile>,
    listed: Option<(Selection, usize)>,
    editor: Option<MessageEditor>,
    scroll_handle: UniformListScrollHandle,
    _subscription: Subscription,
}

impl DetailsPanel {
    pub fn new(store: Entity<RepositoryStore>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&store, |panel, _, cx| panel.follow_store(cx));
        let mut panel = Self {
            store,
            mode: FileListMode::default(),
            collapsed: HashSet::new(),
            files: Vec::new(),
            listed: None,
            editor: None,
            scroll_handle: UniformListScrollHandle::new(),
            _subscription: subscription,
        };
        panel.follow_store(cx);
        panel
    }

    fn follow_store(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let listed = (store.selection().clone(), store.commit_changes_revision());
        if self.listed.as_ref() != Some(&listed) {
            self.listed = Some(listed);
            self.rebuild(cx);
        }
        let selected = self
            .store
            .read(cx)
            .selected_commit()
            .map(|commit| commit.id.as_str());
        if self
            .editor
            .as_ref()
            .is_some_and(|editor| Some(editor.commit.as_str()) != selected)
        {
            self.editor = None;
        }
        cx.notify();
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let mut files = Vec::new();
        let mut list = |changes: &[FileChange], source: DiffSource| {
            let rows = build_file_rows(changes, self.mode, &self.collapsed);
            files.extend(rows.into_iter().map(|row| ListedFile {
                row,
                source: source.clone(),
            }));
        };
        match store.selection() {
            Selection::Commit(id) => {
                if let Some(changes) = store.selected_changes() {
                    list(changes, DiffSource::Commit(id.clone()));
                }
            }
            Selection::WorkingTree | Selection::Nothing => {}
        }
        self.files = files;
        cx.notify();
    }

    pub fn edit_message(&mut self, commit: &str, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.store.read(cx).selected_commit().cloned();
        if let Some(selected) = selected.filter(|selected| selected.id == commit) {
            self.start_editing(&selected, window, cx);
        }
    }

    fn start_editing(&mut self, commit: &Commit, window: &mut Window, cx: &mut Context<Self>) {
        let summary = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Summary")
                .default_value(commit.summary.clone())
        });
        let description = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Description")
                .default_value(commit.body.clone())
        });
        summary.focus_handle(cx).focus(window, cx);
        let original = full_message(&summary.read(cx).value(), &description.read(cx).value());
        self.editor = Some(MessageEditor {
            commit: commit.id.clone(),
            original,
            summary,
            description,
        });
        cx.notify();
    }

    fn cancel_editing(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        cx.notify();
    }

    fn update_message(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else {
            return;
        };
        let summary = editor.summary.read(cx).value();
        if summary.trim().is_empty() {
            return;
        }
        let message = full_message(&summary, &editor.description.read(cx).value());
        let reworded = (message != editor.original).then(|| editor.commit.clone());
        self.cancel_editing(cx);
        if let Some(commit) = reworded {
            self.store
                .update(cx, |store, cx| store.update_message(commit, message, cx));
        }
    }

    fn render_message(&self, commit: &Commit, cx: &Context<Self>) -> AnyElement {
        let palette = Palette::of(cx);
        if let Some(editor) = &self.editor {
            let has_summary = !editor.summary.read(cx).value().trim().is_empty();
            return v_flex()
                .m_2()
                .gap_2()
                .child(Input::new(&editor.summary))
                .child(Textarea::new(&editor.description).h(px(EDITOR_HEIGHT)))
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("cancel-message")
                                .cursor_pointer()
                                .small()
                                .label("Cancel")
                                .on_click(cx.listener(|panel, _, _, cx| panel.cancel_editing(cx))),
                        )
                        .child(
                            Button::new("update-message")
                                .small()
                                .primary()
                                .label("Update message")
                                .clickable_when(has_summary)
                                .on_click(cx.listener(|panel, _, _, cx| panel.update_message(cx))),
                        ),
                )
                .into_any_element();
        }

        let is_head = self.store.read(cx).snapshot().head_id.as_deref() == Some(&commit.id);
        let edited = commit.clone();
        div()
            .m_2()
            .rounded_md()
            .bg(palette.raised)
            .child(
                v_flex()
                    .max_h(px(MESSAGE_MAX_HEIGHT))
                    .p_3()
                    .gap_2()
                    .child(
                        h_flex()
                            .items_start()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_lg()
                                    .text_color(palette.text_strong)
                                    .child(commit.summary.clone()),
                            )
                            .when(is_head, |row| {
                                row.child(
                                    Button::new("edit-message")
                                        .cursor_pointer()
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Pencil)
                                        .tooltip("Edit the message")
                                        .on_click(cx.listener(move |panel, _, window, cx| {
                                            panel.start_editing(&edited, window, cx)
                                        })),
                                )
                            }),
                    )
                    .when(!commit.body.is_empty(), |message| {
                        message.child(
                            div()
                                .min_w_0()
                                .text_sm()
                                .text_color(palette.text)
                                .child(commit.body.clone()),
                        )
                    })
                    .overflow_y_scrollbar(),
            )
            .into_any_element()
    }

    fn set_mode(&mut self, mode: FileListMode, cx: &mut Context<Self>) {
        self.mode = mode;
        self.rebuild(cx);
    }

    fn toggle_folder(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.collapsed.remove(path) {
            self.collapsed.insert(path.to_string());
        }
        self.rebuild(cx);
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let palette = Palette::of(cx);
        let opened = self
            .store
            .read(cx)
            .opened_diff()
            .map(|opened| (opened.change.path.clone(), opened.source.clone()));
        range
            .filter_map(|index| {
                let listed = self.files.get(index)?;
                Some(match &listed.row {
                    FileRow::Folder {
                        path,
                        label,
                        depth,
                        expanded,
                    } => {
                        let menu_store = self.store.clone();
                        let menu_path = path.clone();
                        let path = path.clone();
                        folder_row(
                            ("details-folder", index),
                            label,
                            *depth,
                            *expanded,
                            &palette,
                        )
                        .on_click(
                            cx.listener(move |panel, _, _, cx| panel.toggle_folder(&path, cx)),
                        )
                        .context_menu(move |menu, _, _| folder_items(menu, &menu_store, &menu_path))
                        .into_any_element()
                    }
                    FileRow::File {
                        change,
                        depth,
                        with_directory,
                    } => {
                        let selected = opened.as_ref().is_some_and(|(path, source)| {
                            path == &change.path && source == &listed.source
                        });
                        let opened_change = change.clone();
                        let source = listed.source.clone();
                        let menu_change = change.clone();
                        let menu_source = listed.source.clone();
                        let menu_store = self.store.clone();
                        file_row(
                            ("details-file", index),
                            change,
                            *depth,
                            *with_directory,
                            selected,
                            &palette,
                        )
                        .on_click(cx.listener(move |panel, _, _, cx| {
                            let change = opened_change.clone();
                            let source = source.clone();
                            panel
                                .store
                                .update(cx, |store, cx| store.open_diff(change, source, cx));
                        }))
                        .context_menu(move |menu, _, _| {
                            file_view_items(menu, &menu_store, &menu_change, &menu_source)
                        })
                        .into_any_element()
                    }
                })
            })
            .collect()
    }

    fn render_commit(&self, commit: &Commit, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let id = commit.id.clone();
        let parents = commit.parents.clone();
        let store = self.store.clone();
        let forge = Forge::of_remotes(&self.store.read(cx).snapshot().remotes);
        v_flex()
            .flex_shrink_0()
            .child(
                h_flex()
                    .id("commit-id")
                    .h(px(32.))
                    .px_3()
                    .gap_1()
                    .justify_center()
                    .bg(palette.raised)
                    .border_b_1()
                    .border_color(palette.separator)
                    .cursor_pointer()
                    .text_sm()
                    .text_color(palette.text_muted)
                    .child("commit:")
                    .child(
                        div()
                            .text_color(palette.text_strong)
                            .child(commit.short_id().to_string()),
                    )
                    .child(Icon::new(IconName::Copy).xsmall())
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(id.clone()));
                    }),
            )
            .child(self.render_message(commit, cx))
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_3()
                    .items_start()
                    .child(
                        Avatar::new(commit.author_email.clone())
                            .commit(forge, commit.id.clone())
                            .diameter(px(36.)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_color(palette.text_strong)
                                    .child(commit.author_name.clone()),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(palette.text_muted)
                                    .child(format!(
                                        "authored {}",
                                        local_date_time(commit.author_time)
                                    )),
                            )
                            .when(commit.committer_name != commit.author_name, |people| {
                                people.child(
                                    div()
                                        .text_sm()
                                        .text_color(palette.text_muted)
                                        .child(format!("committed by {}", commit.committer_name)),
                                )
                            }),
                    )
                    .when(!parents.is_empty(), |row| {
                        row.child(
                            h_flex()
                                .flex_shrink_0()
                                .gap_1()
                                .text_sm()
                                .text_color(palette.text_muted)
                                .child("parent:")
                                .children(parents.into_iter().enumerate().map(
                                    |(index, parent)| {
                                        let store = store.clone();
                                        let label = short_id(&parent).to_string();
                                        div()
                                            .id(("parent", index))
                                            .cursor_pointer()
                                            .text_color(palette.accent)
                                            .hover(|link| link.underline())
                                            .child(label)
                                            .on_click(move |_, _, cx| {
                                                let parent = parent.clone();
                                                store.update(cx, |store, cx| {
                                                    store.reveal_commit(parent, cx)
                                                });
                                            })
                                    },
                                )),
                        )
                    }),
            )
    }

    fn render_summary(&self, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let kinds: Vec<ChangeKind> = self
            .store
            .read(cx)
            .selected_changes()
            .unwrap_or_default()
            .iter()
            .map(|change| change.kind)
            .collect();
        let groups = [
            ChangeKind::Modified,
            ChangeKind::Added,
            ChangeKind::Deleted,
            ChangeKind::Renamed,
            ChangeKind::Conflicted,
        ];
        let counts = groups.into_iter().filter_map(|group| {
            let count = kinds
                .iter()
                .filter(|kind| summary_group(**kind) == group)
                .count();
            (count > 0).then(|| {
                h_flex()
                    .gap_1()
                    .child(
                        Icon::new(change_icon(group))
                            .xsmall()
                            .text_color(change_color(group, &palette)),
                    )
                    .child(format!("{count} {}", group.label()))
            })
        });
        let mode = self.mode;
        let file_count = kinds.len();
        v_flex()
            .flex_shrink_0()
            .px_3()
            .py_2()
            .gap_2()
            .text_sm()
            .text_color(palette.text)
            .child(h_flex().flex_wrap().gap_3().children(counts))
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .text_color(palette.text_muted)
                            .child(match file_count {
                                1 => "1 file".to_string(),
                                count => format!("{count} files"),
                            }),
                    )
                    .child(
                        SegmentedControl::new()
                            .segment(
                                "path-mode",
                                IconName::List,
                                "Path",
                                mode == FileListMode::Path,
                                cx.listener(|panel, _, _, cx| {
                                    panel.set_mode(FileListMode::Path, cx)
                                }),
                            )
                            .segment(
                                "tree-mode",
                                IconName::ListTree,
                                "Tree",
                                mode == FileListMode::Tree,
                                cx.listener(|panel, _, _, cx| {
                                    panel.set_mode(FileListMode::Tree, cx)
                                }),
                            ),
                    ),
            )
    }
}

fn summary_group(kind: ChangeKind) -> ChangeKind {
    match kind {
        ChangeKind::Untracked => ChangeKind::Added,
        ChangeKind::TypeChanged => ChangeKind::Modified,
        ChangeKind::Copied => ChangeKind::Renamed,
        other => other,
    }
}

fn full_message(summary: &str, description: &str) -> String {
    let summary = summary.trim();
    let description = description.trim();
    if description.is_empty() {
        summary.to_string()
    } else {
        format!("{summary}\n\n{description}")
    }
}

impl Render for DetailsPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let store = self.store.read(cx);
        let commit = store.selected_commit().cloned();
        let loading = commit.is_some() && store.selected_changes().is_none();
        let title: Option<SharedString> = match store.selection() {
            Selection::Commit(_) => None,
            _ => Some("Nothing selected".into()),
        };

        v_flex()
            .size_full()
            .bg(palette.panel_header)
            .children(commit.as_ref().map(|commit| self.render_commit(commit, cx)))
            .children(title.map(|title| {
                h_flex()
                    .h(px(32.))
                    .px_3()
                    .flex_shrink_0()
                    .justify_center()
                    .bg(palette.raised)
                    .border_b_1()
                    .border_color(palette.separator)
                    .text_sm()
                    .text_color(palette.text_strong)
                    .child(title)
            }))
            .child(self.render_summary(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .overflow_hidden()
                    .bg(palette.panel)
                    .border_t_1()
                    .border_color(palette.separator)
                    .when(loading, |list| {
                        list.child(
                            h_flex()
                                .p_3()
                                .gap_2()
                                .text_sm()
                                .text_color(palette.text_muted)
                                .child(Spinner::new().small())
                                .child("Loading the changes"),
                        )
                    })
                    .when(!loading, |list| {
                        list.child(
                            uniform_list(
                                "details-files",
                                self.files.len(),
                                cx.processor(Self::render_rows),
                            )
                            .track_scroll(&self.scroll_handle)
                            .size_full(),
                        )
                        .vertical_scrollbar(&self.scroll_handle)
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_same_message_when_only_surrounding_whitespace_differs() {
        let original = full_message("Fix A", "Because it broke.");

        assert_eq!(original, "Fix A\n\nBecause it broke.");
        assert_eq!(full_message(" Fix A ", "\nBecause it broke.\n\n"), original);
        assert_ne!(full_message("Fix B", "Because it broke."), original);
        assert_eq!(full_message("Fix A", " \n "), "Fix A");
    }
}
