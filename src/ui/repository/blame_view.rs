use std::ops::Range;

use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Sizable, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle,
    Window, div, px, uniform_list,
};

use crate::git::{BlameCommit, short_id};
use crate::theme::{Palette, code_font_size};
use crate::time::{local_date_time, now, relative_time, relative_time_changes_at};
use crate::ui::avatar::seed_color;
use crate::ui::repository::date_refresh::{DateRefresh, is_scrolled_past};
use crate::ui::repository::store::{Loadable, RepositoryStore};

const LINE_HEIGHT: f32 = 20.;
const GUTTER_WIDTH: f32 = 320.;
const NUMBER_WIDTH: f32 = 52.;
const TAB_REPLACEMENT: &str = "    ";
const UNCOMMITTED_SUMMARY: &str = "Not committed yet";

pub struct BlameView {
    store: Entity<RepositoryStore>,
    scroll_handle: UniformListScrollHandle,
    date_refresh: DateRefresh,
    _subscription: Subscription,
}

impl BlameView {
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let palette = Palette::of(cx);
        let font = cx.theme().mono_font_family.clone();
        let font_size = code_font_size(window, cx);
        let Some(Loadable::Ready(blame)) = self.store.read(cx).blame() else {
            return Vec::new();
        };
        let current_time = now();
        if !is_scrolled_past(&range, &self.scroll_handle, LINE_HEIGHT) {
            let next_date_change = range
                .clone()
                .filter_map(|index| {
                    let commit = blame.commits.get(blame.lines.get(index)?.commit)?;
                    (blame.starts_group(index) && !commit.is_uncommitted()).then_some(commit.time)
                })
                .map(|time| relative_time_changes_at(current_time, time))
                .min();
            self.date_refresh.notify_at(next_date_change, cx);
        }
        range
            .filter_map(|index| {
                let line = blame.lines.get(index)?;
                let commit = blame.commits.get(line.commit)?;
                let starts_group = blame.starts_group(index);
                let row = h_flex()
                    .h(px(LINE_HEIGHT))
                    .w_full()
                    .when(starts_group && index > 0, |row| {
                        row.border_t_1().border_color(palette.hover)
                    })
                    .child(self.render_gutter(index, commit, starts_group, current_time, &palette))
                    .child(
                        div()
                            .w(px(NUMBER_WIDTH))
                            .flex_shrink_0()
                            .pr_3()
                            .text_right()
                            .text_sm()
                            .text_color(palette.text_muted)
                            .child((index + 1).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .font_family(font.clone())
                            .text_size(font_size)
                            .text_color(palette.text)
                            .child(line.text.replace('\t', TAB_REPLACEMENT)),
                    );
                Some(row.into_any_element())
            })
            .collect()
    }

    fn render_gutter(
        &self,
        index: usize,
        commit: &BlameCommit,
        starts_group: bool,
        current_time: i64,
        palette: &Palette,
    ) -> impl IntoElement + use<> {
        let is_uncommitted = commit.is_uncommitted();
        let color = if is_uncommitted {
            palette.text_muted
        } else {
            seed_color(&commit.id)
        };
        let summary: SharedString = if is_uncommitted {
            UNCOMMITTED_SUMMARY.into()
        } else {
            commit.summary.clone().into()
        };
        let details: SharedString = if is_uncommitted {
            UNCOMMITTED_SUMMARY.into()
        } else {
            format!(
                "{}\n{}, {}\n{}",
                commit.summary,
                commit.author,
                local_date_time(commit.time),
                short_id(&commit.id)
            )
            .into()
        };
        let author = format!(
            "{}, {}",
            commit.author,
            relative_time(current_time, commit.time)
        );
        let store = self.store.clone();
        let id = commit.id.clone();
        let hover = palette.hover;
        h_flex()
            .id(("blame-line", index))
            .w(px(GUTTER_WIDTH))
            .h_full()
            .flex_shrink_0()
            .px_2()
            .gap_2()
            .border_l_3()
            .border_color(color)
            .bg(palette.panel)
            .text_sm()
            .hover(move |gutter| gutter.bg(hover))
            .tooltip(move |window, cx| Tooltip::new(details.clone()).build(window, cx))
            .when(starts_group, |gutter| {
                gutter
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_color(palette.text)
                            .child(summary),
                    )
                    .when(!is_uncommitted, |gutter| {
                        gutter.child(
                            div()
                                .flex_shrink_0()
                                .max_w(px(GUTTER_WIDTH / 2.))
                                .truncate()
                                .text_color(palette.text_muted)
                                .child(author),
                        )
                    })
            })
            .when(!is_uncommitted, |gutter| {
                gutter.cursor_pointer().on_click(move |_, _, cx| {
                    let id = id.clone();
                    store.update(cx, |store, cx| store.reveal_commit(id, cx));
                })
            })
    }
}

impl Render for BlameView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let centered = || {
            h_flex()
                .size_full()
                .justify_center()
                .gap_2()
                .text_color(palette.text_muted)
        };
        let store = self.store.read(cx);
        if store.opened_diff().is_some_and(|opened| opened.is_binary()) {
            return centered()
                .child(
                    "Blame follows the lines of a text file, so it is not shown for binary files",
                )
                .into_any_element();
        }
        match store.blame() {
            None | Some(Loadable::Loading) => centered()
                .child(Spinner::new().small())
                .child("Loading the blame")
                .into_any_element(),
            Some(Loadable::Failed(_)) => centered()
                .child("This file cannot be blamed in this revision")
                .into_any_element(),
            Some(Loadable::Ready(blame)) if blame.lines.is_empty() => {
                centered().child("This file is empty").into_any_element()
            }
            Some(Loadable::Ready(blame)) => div()
                .relative()
                .size_full()
                .bg(palette.canvas)
                .child(
                    uniform_list(
                        "blame-lines",
                        blame.lines.len(),
                        cx.processor(Self::render_rows),
                    )
                    .track_scroll(&self.scroll_handle)
                    .size_full(),
                )
                .vertical_scrollbar(&self.scroll_handle)
                .into_any_element(),
        }
    }
}
