use std::collections::HashSet;
use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, ClipboardItem, Context, Entity, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, px,
};

use crate::avatars::Forge;
use crate::git::{ChangeKind, Commit, FileChange, Head, PendingOperation, short_id};
use crate::theme::{ActionColors, Palette};
use crate::time::local_date_time;
use crate::ui::avatar::Avatar;
use crate::ui::clickable::Clickable;
use crate::ui::repository::file_list::{
    FILE_ROW_HEIGHT, change_color, change_icon, file_row, folder_row,
};
use crate::ui::repository::file_rows::{FileListMode, FileRow, build_file_rows};
use crate::ui::repository::fold::{Foldable, FoldingList};
use crate::ui::repository::menus::{file_view_items, folder_items};
use crate::ui::repository::store::{DiffSource, RepositoryStore, Selection};
use crate::ui::segmented::SegmentedControl;
use crate::ui::spinner::Spinner;

const MESSAGE_MAX_HEIGHT: f32 = 220.;
const EDITOR_HEIGHT: f32 = 96.;
const SUMMARY_LENGTH: i64 = 72;

#[derive(PartialEq)]
struct ListedFile {
    row: FileRow,
    source: DiffSource,
}

impl Foldable for ListedFile {
    fn expansion(&self) -> Option<(&str, bool)> {
        self.row.expansion()
    }
}

struct MessageEditor {
    commit: String,
    original: String,
    summary: Entity<InputState>,
    description: Entity<TextareaState>,
    _subscription: Subscription,
}

#[derive(Clone, PartialEq)]
struct RewordKey {
    commit: String,
    head: Option<Head>,
    head_id: Option<String>,
    pending: Option<PendingOperation>,
}

struct Rewording {
    key: RewordKey,
    changed_commits: Option<usize>,
}

pub struct DetailsPanel {
    store: Entity<RepositoryStore>,
    mode: FileListMode,
    collapsed: HashSet<String>,
    files: FoldingList<ListedFile>,
    listed: Option<(Selection, usize)>,
    editor: Option<MessageEditor>,
    rewording: Option<Rewording>,
    _subscription: Subscription,
}

impl DetailsPanel {
    pub fn new(store: Entity<RepositoryStore>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&store, |panel, _, cx| panel.follow_store(cx));
        let mut panel = Self {
            store,
            mode: FileListMode::default(),
            collapsed: HashSet::new(),
            files: FoldingList::new(FILE_ROW_HEIGHT),
            listed: None,
            editor: None,
            rewording: None,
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
        let changed_commits = self.follow_rewording(cx);
        let selected = self
            .store
            .read(cx)
            .selected_commit()
            .map(|commit| &*commit.id);
        if self.editor.as_ref().is_some_and(|editor| {
            Some(editor.commit.as_str()) != selected || changed_commits.is_none()
        }) {
            self.editor = None;
        }
        cx.notify();
    }

    fn follow_rewording(&mut self, cx: &Context<Self>) -> Option<usize> {
        let store = self.store.read(cx);
        let snapshot = store.snapshot();
        let key = RewordKey {
            commit: store.selected_commit()?.id.to_string(),
            head: snapshot.head.clone(),
            head_id: snapshot.head_id.clone(),
            pending: snapshot.pending,
        };
        match &self.rewording {
            Some(rewording) if rewording.key == key => rewording.changed_commits,
            _ => {
                let changed_commits = snapshot.commits_changed_by_rewording(&key.commit);
                self.rewording = Some(Rewording {
                    key,
                    changed_commits,
                });
                changed_commits
            }
        }
    }

    fn changed_commits(&self, commit: &str) -> Option<usize> {
        self.rewording
            .as_ref()
            .filter(|rewording| rewording.key.commit == commit)
            .and_then(|rewording| rewording.changed_commits)
    }

    fn listed_files(&self, cx: &App) -> Vec<ListedFile> {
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
        files
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let files = self.listed_files(cx);
        self.files.set_rows(files);
        cx.notify();
    }

    pub fn edit_message(&mut self, commit: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.follow_rewording(cx);
        let selected = self.store.read(cx).selected_commit().cloned();
        if let Some(selected) = selected.filter(|selected| *selected.id == *commit) {
            self.start_editing(&selected, window, cx);
        }
    }

    fn start_editing(&mut self, commit: &Commit, window: &mut Window, cx: &mut Context<Self>) {
        if self.changed_commits(&commit.id).is_none() {
            return;
        }
        let summary = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Summary")
                .default_value(commit.summary.clone())
        });
        let subscription = cx.subscribe(&summary, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let description = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Description")
                .default_value(commit.body.clone())
        });
        summary.focus_handle(cx).focus(window, cx);
        let original = full_message(&summary.read(cx).value(), &description.read(cx).value());
        self.editor = Some(MessageEditor {
            commit: commit.id.to_string(),
            original,
            summary,
            description,
            _subscription: subscription,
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
        let changed_commits = self.changed_commits(&commit.id);
        if let Some(editor) = &self.editor {
            let summary = editor.summary.read(cx).value();
            let has_summary = !summary.trim().is_empty();
            let remaining = remaining_summary_length(&summary);
            let note = changed_commits.filter(|count| *count > 1).map(|count| {
                format!("Rewording this commit message will cause {count} commits to be rebased.")
            });
            return v_flex()
                .m_2()
                .gap_3()
                .child(
                    v_flex()
                        .gap_2()
                        .child(
                            Input::new(&editor.summary).suffix(
                                div()
                                    .text_sm()
                                    .text_color(if remaining < 0 {
                                        palette.danger
                                    } else {
                                        palette.text_muted
                                    })
                                    .child(remaining.to_string()),
                            ),
                        )
                        .child(Textarea::new(&editor.description).h(px(EDITOR_HEIGHT))),
                )
                .children(note.map(|note| div().text_sm().text_color(palette.text).child(note)))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            action_button("update-message", "Update Message", palette.stage, cx)
                                .clickable_when(has_summary)
                                .on_click(cx.listener(|panel, _, _, cx| panel.update_message(cx))),
                        )
                        .child(
                            action_button("cancel-message", "Cancel Reword", palette.unstage, cx)
                                .cursor_pointer()
                                .on_click(cx.listener(|panel, _, _, cx| panel.cancel_editing(cx))),
                        ),
                )
                .into_any_element();
        }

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
                                    .child(SharedString::from(&*commit.summary)),
                            )
                            .when(changed_commits.is_some(), |row| {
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
                                .child(SharedString::from(&*commit.body)),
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
        let files = self.listed_files(cx);
        self.files.toggle_rows(path, files, cx);
        cx.notify();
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
        let cx = &*cx;
        self.files
            .render_items(range, |index, listed| match &listed.row {
                FileRow::Folder {
                    path,
                    label,
                    depth,
                    expanded,
                } => {
                    let menu_store = self.store.clone();
                    let menu_path = path.clone();
                    let toggled = path.clone();
                    folder_row(
                        ("details-folder", index),
                        label,
                        *depth,
                        *expanded,
                        self.files.openness_of(path, *expanded),
                        &palette,
                    )
                    .on_click(cx.listener(move |panel, _, _, cx| panel.toggle_folder(&toggled, cx)))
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
    }

    fn render_commit(&self, commit: &Commit, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let id = commit.id.to_string();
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
                v_flex()
                    .px_3()
                    .py_2()
                    .gap_1p5()
                    .text_sm()
                    .text_color(palette.text_muted)
                    .child(
                        h_flex()
                            .gap_3()
                            .child(
                                Avatar::new(commit.author_email.clone())
                                    .commit(forge, commit.id.to_string())
                                    .diameter(px(36.)),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_base()
                                            .text_color(palette.text_strong)
                                            .child(SharedString::from(&commit.author_name)),
                                    )
                                    .child(div().truncate().child(format!(
                                        "authored {}",
                                        local_date_time(commit.author_time)
                                    ))),
                            ),
                    )
                    .when(commit.committer_name != commit.author_name, |details| {
                        details.child(
                            div()
                                .id("committer")
                                .truncate()
                                .child(format!("committed by {}", commit.committer_name)),
                        )
                    })
                    .when(!parents.is_empty(), |details| {
                        details.child(
                            h_flex()
                                .id("parents")
                                .flex_wrap()
                                .gap_x_1()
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
                                                    store.reveal_commit(parent.to_string(), cx)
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

fn action_button(id: &'static str, label: &'static str, colors: ActionColors, cx: &App) -> Button {
    colors.paint(Button::new(id).flex_1(), cx).label(label)
}

fn remaining_summary_length(summary: &str) -> i64 {
    SUMMARY_LENGTH - summary.chars().count() as i64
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.files.advance(window, cx);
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
                                .child(Spinner::new())
                                .child("Loading the changes"),
                        )
                    })
                    .when(!loading, |list| {
                        list.child(self.files.virtual_list(
                            cx.entity(),
                            "details-files",
                            Self::render_rows,
                        ))
                        .vertical_scrollbar(self.files.scroll_handle())
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui_kit::{AnyWindowHandle, TestAppContext, WindowOptions};

    use super::*;
    use crate::git::test_support::TestRepository;
    use crate::settings::{ProfileDraft, Settings, SettingsStore};
    use crate::{theme, ui};

    fn open_panel(
        test: &TestRepository,
        cx: &mut TestAppContext,
    ) -> (
        AnyWindowHandle,
        Entity<RepositoryStore>,
        Entity<DetailsPanel>,
    ) {
        let mut settings = Settings::default();
        settings.add_profile(&ProfileDraft {
            name: "Work".to_string(),
            git_name: "Ada Lovelace".to_string(),
            git_email: "ada@example.com".to_string(),
        });
        let opened = cx.update(|cx| {
            ui::init(cx);
            theme::init(cx);
            SettingsStore::keep_in_memory(settings, cx);
            let store = cx.new(|cx| RepositoryStore::new(test.repository.clone(), cx));
            let shown = store.clone();
            let (handle, panel) = gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|cx| DetailsPanel::new(shown, cx))
            })
            .unwrap();
            (handle, store, panel)
        });
        cx.run_until_parked();
        opened
    }

    fn open_editor(
        handle: AnyWindowHandle,
        store: &Entity<RepositoryStore>,
        panel: &Entity<DetailsPanel>,
        commit: &str,
        cx: &mut TestAppContext,
    ) -> bool {
        store.update(cx, |store, cx| {
            store.select(Selection::Commit(commit.to_string()), cx)
        });
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            panel.update(cx, |panel, cx| panel.edit_message(commit, window, cx));
        })
        .unwrap();
        cx.read(|cx| panel.read(cx).editor.is_some())
    }

    fn open_commit_tree(
        cx: &mut TestAppContext,
    ) -> (TestRepository, AnyWindowHandle, Entity<DetailsPanel>) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.write("README.md", "readme\n");
        test.write("src/main.rs", "main\n");
        test.write("src/ui/app.rs", "app\n");
        let commit = test.commit_file("docs/guide.md", "guide\n", "Second");
        let (handle, store, panel) = open_panel(&test, cx);
        store.update(cx, |store, cx| store.select(Selection::Commit(commit), cx));
        panel.update(cx, |panel, cx| panel.set_mode(FileListMode::Tree, cx));
        cx.run_until_parked();
        draw(handle, cx);
        (test, handle, panel)
    }

    fn draw(handle: AnyWindowHandle, cx: &mut TestAppContext) {
        cx.update_window(handle, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
    }

    fn files(panel: &Entity<DetailsPanel>, cx: &TestAppContext) -> usize {
        cx.read(|cx| panel.read(cx).files.rows().len())
    }

    fn openness(panel: &Entity<DetailsPanel>, cx: &TestAppContext) -> Option<f32> {
        cx.read(|cx| panel.read(cx).files.openness())
    }

    #[gpui_kit::test]
    fn a_commit_folder_unfolds_progressively_and_a_new_list_mode_ends_the_fold(
        cx: &mut TestAppContext,
    ) {
        let (_test, handle, panel) = open_commit_tree(cx);
        assert_eq!(files(&panel, cx), 7);
        panel.update(cx, |panel, cx| panel.toggle_folder("src/", cx));
        cx.executor().advance_clock(Duration::from_millis(200));
        draw(handle, cx);
        assert_eq!(files(&panel, cx), 4);
        assert_eq!(openness(&panel, cx), None);

        panel.update(cx, |panel, cx| panel.toggle_folder("src/", cx));
        assert_eq!(files(&panel, cx), 7);
        assert_eq!(openness(&panel, cx), Some(0.));
        assert_eq!(cx.read(|cx| panel.read(cx).files.item_count()), 5);
        cx.executor().advance_clock(Duration::from_millis(100));
        draw(handle, cx);
        assert!(openness(&panel, cx).is_some_and(|openness| openness > 0. && openness < 1.));

        panel.update(cx, |panel, cx| panel.set_mode(FileListMode::Path, cx));
        assert_eq!(openness(&panel, cx), None);
        assert_eq!(files(&panel, cx), 4);
    }

    #[gpui_kit::test]
    fn commit_folders_fold_at_once_when_motion_is_reduced(cx: &mut TestAppContext) {
        let (_test, _handle, panel) = open_commit_tree(cx);
        cx.update(|cx| cx.set_reduce_motion(true));

        panel.update(cx, |panel, cx| panel.toggle_folder("src/", cx));

        assert_eq!(openness(&panel, cx), None);
        assert_eq!(files(&panel, cx), 4);
    }

    #[gpui_kit::test]
    fn offers_the_pencil_on_every_commit_of_the_checked_out_branch_only(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        let root = test.commit_file("a.txt", "a\n", "First");
        test.git(&["switch", "--quiet", "--create", "side"]);
        let outside = test.commit_file("b.txt", "b\n", "Side");
        test.git(&["switch", "--quiet", "main"]);
        let middle = test.commit_file("c.txt", "c\n", "Middle");
        let head = test.commit_file("d.txt", "d\n", "Head");
        let (handle, store, panel) = open_panel(&test, cx);
        let pencil = |commit: &str, cx: &mut TestAppContext| {
            let shown = open_editor(handle, &store, &panel, commit, cx);
            let count = cx.read(|cx| panel.read(cx).changed_commits(commit));
            (shown, count)
        };

        assert_eq!(pencil(&head, cx), (true, Some(1)));
        assert_eq!(pencil(&middle, cx), (true, Some(2)));
        assert_eq!(pencil(&root, cx), (true, Some(3)));
        assert_eq!(pencil(&outside, cx), (false, None));
    }

    #[gpui_kit::test]
    fn updates_the_message_of_an_older_commit_as_one_undoable_step(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        let second = test.commit_file("b.txt", "b\n", "Second");
        let tip = test.commit_file("c.txt", "c\n", "Third");
        let (handle, store, panel) = open_panel(&test, cx);

        assert!(open_editor(handle, &store, &panel, &second, cx));
        let field = cx.read(|cx| panel.read(cx).editor.as_ref().unwrap().summary.clone());
        cx.update_window(handle, |_, window, cx| {
            field.update(cx, |field, cx| {
                field.set_value("Second, reworded", window, cx);
                cx.emit(InputEvent::Change);
            });
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| remaining_summary_length(&field.read(cx).value())),
            56
        );
        panel.update(cx, |panel, cx| panel.update_message(cx));
        cx.run_until_parked();

        assert_eq!(
            test.git(&["log", "--format=%s"]),
            "Third\nSecond, reworded\nFirst\n"
        );
        assert_eq!(
            cx.read(|cx| store.read(cx).undo_label()),
            Some("message change")
        );
        store.update(cx, |store, cx| store.undo(cx));
        cx.run_until_parked();
        assert_eq!(test.repository.head_id(), Some(tip));
    }

    #[test]
    fn builds_the_same_message_when_only_surrounding_whitespace_differs() {
        let original = full_message("Fix A", "Because it broke.");

        assert_eq!(original, "Fix A\n\nBecause it broke.");
        assert_eq!(full_message(" Fix A ", "\nBecause it broke.\n\n"), original);
        assert_ne!(full_message("Fix B", "Because it broke."), original);
        assert_eq!(full_message("Fix A", " \n "), "Fix A");
    }
}
