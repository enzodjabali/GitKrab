use std::collections::HashSet;
use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, ClipboardItem, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    UniformListScrollHandle, Window, div, px, uniform_list,
};

use crate::git::{ChangeKind, Commit, FileChange, short_id};
use crate::theme::Palette;
use crate::time::local_date_time;
use crate::ui::avatar::Avatar;
use crate::ui::repository::file_list::{change_color, change_icon, file_row, folder_row};
use crate::ui::repository::file_rows::{FileListMode, FileRow, build_file_rows};
use crate::ui::repository::store::{DiffSource, RepositoryStore, Selection};
use crate::ui::segmented::SegmentedControl;

const MESSAGE_MAX_HEIGHT: f32 = 220.;

struct ListedFile {
    row: FileRow,
    source: DiffSource,
}

pub struct DetailsPanel {
    store: Entity<RepositoryStore>,
    mode: FileListMode,
    collapsed: HashSet<String>,
    files: Vec<ListedFile>,
    scroll_handle: UniformListScrollHandle,
    _subscription: Subscription,
}

impl DetailsPanel {
    pub fn new(store: Entity<RepositoryStore>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&store, |panel, _, cx| panel.rebuild(cx));
        let mut panel = Self {
            store,
            mode: FileListMode::default(),
            collapsed: HashSet::new(),
            files: Vec::new(),
            scroll_handle: UniformListScrollHandle::new(),
            _subscription: subscription,
        };
        panel.rebuild(cx);
        panel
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
            Selection::WorkingTree => {
                let status = &store.snapshot().status;
                list(&status.conflicted, DiffSource::Unstaged);
                list(&status.unstaged, DiffSource::Unstaged);
                list(&status.staged, DiffSource::Staged);
            }
            Selection::Nothing => {}
        }
        self.files = files;
        cx.notify();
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
            .child(
                div().m_2().rounded_md().bg(palette.raised).child(
                    v_flex()
                        .max_h(px(MESSAGE_MAX_HEIGHT))
                        .p_3()
                        .gap_2()
                        .child(
                            div()
                                .font_semibold()
                                .text_color(palette.text_strong)
                                .child(commit.summary.clone()),
                        )
                        .when(!commit.body.is_empty(), |message| {
                            message.child(
                                div()
                                    .text_sm()
                                    .text_color(palette.text)
                                    .child(commit.body.clone()),
                            )
                        })
                        .overflow_y_scrollbar(),
                ),
            )
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_3()
                    .items_start()
                    .child(Avatar::new(commit.author_email.clone()).diameter(px(36.)))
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
                                    .text_xs()
                                    .text_color(palette.text_muted)
                                    .child(format!(
                                        "authored {}",
                                        local_date_time(commit.author_time)
                                    )),
                            )
                            .when(commit.committer_name != commit.author_name, |people| {
                                people.child(
                                    div()
                                        .text_xs()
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
                                .text_xs()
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
                                                store.update(cx, |store, cx| {
                                                    store.reveal(&parent, cx)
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
            .files
            .iter()
            .filter_map(|listed| match &listed.row {
                FileRow::File { change, .. } => Some(change.kind),
                FileRow::Folder { .. } => None,
            })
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
                            .text_xs()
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

impl Render for DetailsPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let store = self.store.read(cx);
        let commit = store.selected_commit().cloned();
        let loading = commit.is_some() && store.selected_changes().is_none();
        let title: Option<SharedString> = match store.selection() {
            Selection::WorkingTree => Some("Working directory".into()),
            Selection::Nothing => Some("Nothing selected".into()),
            Selection::Commit(_) => None,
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
