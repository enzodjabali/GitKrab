use std::ops::Range;

use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, ClipboardItem, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    UniformListScrollHandle, Window, div, px, uniform_list,
};

use crate::avatars::Forge;
use crate::git::{FileRevision, short_id};
use crate::theme::Palette;
use crate::time::{now, relative_time, relative_time_changes_at};
use crate::ui::avatar::Avatar;
use crate::ui::repository::date_refresh::{DateRefresh, is_scrolled_past};
use crate::ui::repository::menus::show_in_file_manager;
use crate::ui::repository::store::{DiffSource, Loadable, RepositoryStore};

pub const FILE_HISTORY_WIDTH: f32 = 320.;
const ROW_HEIGHT: f32 = 46.;

pub struct FileHistoryList {
    store: Entity<RepositoryStore>,
    scroll_handle: UniformListScrollHandle,
    date_refresh: DateRefresh,
    _subscription: Subscription,
}

impl FileHistoryList {
    pub fn new(store: Entity<RepositoryStore>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            scroll_handle: UniformListScrollHandle::new(),
            date_refresh: DateRefresh::default(),
            _subscription: subscription,
        }
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let palette = Palette::of(cx);
        let store = self.store.read(cx);
        let Some(Loadable::Ready(revisions)) = store.file_history() else {
            return Vec::new();
        };
        let shown = match store.opened_diff().map(|opened| &opened.source) {
            Some(DiffSource::Commit(id)) => Some(id.as_str()),
            _ => None,
        };
        let current_time = now();
        if !is_scrolled_past(&range, &self.scroll_handle, ROW_HEIGHT) {
            let next_date_change = range
                .clone()
                .filter_map(|index| revisions.get(index))
                .map(|revision| relative_time_changes_at(current_time, revision.commit.author_time))
                .min();
            self.date_refresh.notify_at(next_date_change, cx);
        }
        let forge = Forge::of_remotes(&store.snapshot().remotes);
        range
            .filter_map(|index| {
                let revision = revisions.get(index)?;
                let selected = shown == Some(&*revision.commit.id);
                Some(self.render_row(
                    index,
                    revision,
                    selected,
                    (current_time, forge.as_ref()),
                    &palette,
                    cx,
                ))
            })
            .collect()
    }

    fn render_row(
        &self,
        index: usize,
        revision: &FileRevision,
        selected: bool,
        (current_time, forge): (i64, Option<&Forge>),
        palette: &Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let commit = &revision.commit;
        let hover = palette.hover;
        let store = self.store.clone();
        let id = commit.id.to_string();
        let path = revision.change.path.clone();
        h_flex()
            .id(("file-revision", index))
            .h(px(ROW_HEIGHT))
            .w_full()
            .px_3()
            .gap_2()
            .cursor_pointer()
            .when(selected, |row| row.bg(palette.selection))
            .when(!selected, |row| row.hover(move |row| row.bg(hover)))
            .child(
                Avatar::new(commit.author_email.clone())
                    .commit(forge.cloned(), id.clone())
                    .diameter(px(26.)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .text_color(palette.text_strong)
                            .child(SharedString::from(&*commit.summary)),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .text_color(palette.text_muted)
                            .child(
                                div()
                                    .truncate()
                                    .child(SharedString::from(&commit.author_name)),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .child(relative_time(current_time, commit.author_time)),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .child(short_id(&commit.id).to_string()),
                            ),
                    ),
            )
            .on_click(cx.listener(move |list, _, _, cx| {
                list.store
                    .update(cx, |store, cx| store.open_file_revision(index, cx));
            }))
            .context_menu(move |menu, _, _| {
                let shown = show_in_file_manager(&store, path.clone());
                let store = store.clone();
                let revealed = id.clone();
                let copied = id.clone();
                menu.item(
                    PopupMenuItem::new("Show in the graph").on_click(move |_, _, cx| {
                        let id = revealed.clone();
                        store.update(cx, |store, cx| store.reveal_commit(id, cx));
                    }),
                )
                .item(shown)
                .item(
                    PopupMenuItem::new("Copy the commit id").on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                    }),
                )
            })
            .into_any_element()
    }
}

impl Render for FileHistoryList {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let message = |text: SharedString| {
            div()
                .p_4()
                .text_sm()
                .text_color(palette.text_muted)
                .child(text)
                .into_any_element()
        };
        let content = match self.store.read(cx).file_history() {
            None | Some(Loadable::Loading) => h_flex()
                .p_4()
                .gap_2()
                .text_sm()
                .text_color(palette.text_muted)
                .child(Spinner::new().small())
                .child("Loading the history")
                .into_any_element(),
            Some(Loadable::Failed(error)) => message(error.clone()),
            Some(Loadable::Ready(revisions)) if revisions.is_empty() => {
                message("This file has no history yet".into())
            }
            Some(Loadable::Ready(revisions)) => div()
                .relative()
                .size_full()
                .child(
                    uniform_list(
                        "file-revisions",
                        revisions.len(),
                        cx.processor(Self::render_rows),
                    )
                    .track_scroll(&self.scroll_handle)
                    .size_full(),
                )
                .vertical_scrollbar(&self.scroll_handle)
                .into_any_element(),
        };
        div()
            .w(px(FILE_HISTORY_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(palette.panel)
            .border_r_1()
            .border_color(palette.separator)
            .child(content)
    }
}
