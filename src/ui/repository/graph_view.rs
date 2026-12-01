use std::ops::Range;

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::POPUP_PRIORITY;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, DismissEvent, Div, ElementId, Entity,
    FocusHandle, Focusable, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, ParentElement, Pixels, Point, Render, ScrollEvent, ScrollStrategy,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Subscription, Task,
    UniformListScrollHandle, Window, anchored, canvas, deferred, div, point, px, uniform_list,
};

use crate::git::{ChangeKind, WorkingStatus};
use crate::graph::GraphRow;
use crate::history::{HistoryRow, RefLabel, RefLabelKind, Snapshot};
use crate::theme::{Palette, mix};
use crate::time::{now, relative_time};
use crate::ui::clickable::Clickable;
use crate::ui::repository::graph_canvas::{
    BAND_INSET, GraphColumn, NodeKind, ROW_HEIGHT, RowPainter,
};
use crate::ui::repository::label_list::{
    CLOSE_DELAY, LabelList, LabelRow, OPEN_DELAY, Timer, remotes_tooltip, trailing_icons,
};
use crate::ui::repository::menus::{
    branch_menu, commit_menu, remote_branch_menu, stash_menu, tag_menu, working_tree_menu,
};
use crate::ui::repository::reference_drop::{DraggedReference, with_reference_drop};
use crate::ui::repository::store::{RepositoryStore, StoreEvent};

const LABELS_WIDTH: f32 = 200.;
const LABELS_MIN_WIDTH: f32 = 48.;
const MESSAGE_MIN_WIDTH: f32 = 150.;
const LABEL_HEIGHT: f32 = ROW_HEIGHT - BAND_INSET * 2.;
const LABEL_MAX_WIDTH: f32 = 150.;
const TIME_WIDTH: f32 = 110.;
const SUMMARY_MIN_WIDTH: f32 = 120.;
const MESSAGE_SPACING: f32 = 26.5;
const LOAD_MORE_MARGIN: usize = 400;
const PAGE_ROWS: isize = 20;
const WORKING_TREE_TITLE: &str = "// WIP";
const SEARCH_WIDTH: f32 = 260.;
const SEARCH_MIN_WIDTH: f32 = 100.;
const SEARCH_DELAY: Duration = Duration::from_millis(60);
const UNMATCHED_OPACITY: f32 = 0.35;
const LABEL_LIST_MAX_WIDTH: f32 = 400.;
const LABEL_LIST_PADDING: f32 = 4.;
const LABEL_LIST_INSET: f32 = LABEL_LIST_PADDING + 1.;
const LABEL_LIST_GAP: f32 = 4.;
const LABEL_LIST_PRIORITY: usize = 1;
const WINDOW_MARGIN: f32 = 8.;

pub struct GraphView {
    store: Entity<RepositoryStore>,
    scroll_handle: UniformListScrollHandle,
    focus_handle: FocusHandle,
    search_input: Entity<InputState>,
    search_is_open: bool,
    pending_search: Option<Task<()>>,
    search_waiting: bool,
    label_list: LabelList,
    label_list_timer: Option<Task<()>>,
    label_menu: Option<LabelMenu>,
    _subscriptions: Vec<Subscription>,
}

struct LabelMenu {
    menu: Entity<PopupMenu>,
    position: Point<Pixels>,
    previous_focus: Option<FocusHandle>,
    _dismissed: Subscription,
}

impl GraphView {
    pub fn new(
        store: Entity<RepositoryStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search commits"));
        let subscriptions = vec![
            cx.subscribe(&search_input, Self::on_search_input),
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&store, |view, store, event: &StoreEvent, cx| {
                if matches!(event, StoreEvent::Revealed)
                    && let Some(index) = store.read(cx).selected_index()
                {
                    view.scroll_handle
                        .scroll_to_item(index, ScrollStrategy::Center);
                    cx.notify();
                }
            }),
        ];
        Self {
            store,
            scroll_handle: UniformListScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            search_input,
            search_is_open: false,
            pending_search: None,
            search_waiting: false,
            label_list: LabelList::default(),
            label_list_timer: None,
            label_menu: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_is_open = true;
        self.search_input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_is_open = false;
        self.pending_search = None;
        self.search_waiting = false;
        self.search_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.store.update(cx, |store, cx| store.clear_search(cx));
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn on_search_input(
        &mut self,
        _input: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => self.search_after_delay(cx),
            InputEvent::PressEnter { shift: true, .. } => self
                .store
                .update(cx, |store, cx| store.select_previous_match(cx)),
            InputEvent::PressEnter { .. } => self
                .store
                .update(cx, |store, cx| store.select_next_match(cx)),
            _ => {}
        }
    }

    fn search_after_delay(&mut self, cx: &mut Context<Self>) {
        self.search_waiting = true;
        cx.notify();
        self.pending_search = Some(cx.spawn(async move |view, cx| {
            cx.background_executor().timer(SEARCH_DELAY).await;
            view.update(cx, |view, cx| {
                view.search_waiting = false;
                let query = view.search_input.read(cx).value();
                view.store
                    .update(cx, |store, cx| store.search_commits(&query, cx));
            })
            .ok();
        }));
    }

    fn on_search_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "escape" {
            self.close_search(window, cx);
            cx.stop_propagation();
        }
    }

    fn render_search(&self, palette: &Palette, cx: &Context<Self>) -> impl IntoElement {
        let search = self.store.read(cx).search();
        let position = match (search.current(), search.count()) {
            _ if self.search_waiting || search.is_running() => "...".to_string(),
            _ if !search.is_active() => String::new(),
            (_, 0) => "No results".to_string(),
            (Some(current), count) => format!("{} of {count}", current + 1),
            (None, count) => count.to_string(),
        };
        let has_matches = search.count() > 0;
        let bar = h_flex()
            .min_w_0()
            .p_1()
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(palette.raised)
            .bg(palette.panel_header)
            .shadow_md()
            .occlude()
            .on_key_down(cx.listener(Self::on_search_key_down))
            .child(
                div().w(px(SEARCH_WIDTH)).min_w(px(SEARCH_MIN_WIDTH)).child(
                    Input::new(&self.search_input)
                        .small()
                        .prefix(Icon::new(IconName::Search).small()),
                ),
            )
            .child(
                div()
                    .min_w(px(70.))
                    .px_1()
                    .text_sm()
                    .text_color(palette.text_muted)
                    .child(position),
            )
            .child(
                Button::new("previous-match")
                    .ghost()
                    .small()
                    .icon(IconName::ChevronUp)
                    .tooltip("Previous result")
                    .clickable_when(has_matches)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.store
                            .update(cx, |store, cx| store.select_previous_match(cx));
                    })),
            )
            .child(
                Button::new("next-match")
                    .ghost()
                    .small()
                    .icon(IconName::ChevronDown)
                    .tooltip("Next result")
                    .clickable_when(has_matches)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.store
                            .update(cx, |store, cx| store.select_next_match(cx));
                    })),
            )
            .child(
                Button::new("close-search")
                    .cursor_pointer()
                    .ghost()
                    .small()
                    .icon(IconName::X)
                    .tooltip("Close the search")
                    .on_click(cx.listener(|view, _, window, cx| view.close_search(window, cx))),
            );
        h_flex()
            .absolute()
            .top_2()
            .left_4()
            .right_4()
            .justify_end()
            .child(bar)
    }

    fn select_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
        self.store
            .update(cx, |store, cx| store.select_row(index, cx));
    }

    fn move_selection(&mut self, offset: isize, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let count = store.snapshot().rows.len();
        if count == 0 {
            return;
        }
        let current = store.selected_index().unwrap_or(0) as isize;
        let target = (current + offset).clamp(0, count as isize - 1) as usize;
        self.store
            .update(cx, |store, cx| store.select_row(target, cx));
        self.scroll_handle
            .scroll_to_item(target, ScrollStrategy::Nearest);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_label_list(cx);
        let everything = isize::MAX / 2;
        match event.keystroke.key.as_str() {
            "down" => self.move_selection(1, cx),
            "up" => self.move_selection(-1, cx),
            "pagedown" => self.move_selection(PAGE_ROWS, cx),
            "pageup" => self.move_selection(-PAGE_ROWS, cx),
            "home" => self.move_selection(-everything, cx),
            "end" => self.move_selection(everything, cx),
            _ => {}
        }
    }

    fn point_labels(&mut self, row: LabelRow, hovered: bool, cx: &mut Context<Self>) {
        let timer = self.label_list.point_labels(row, hovered);
        self.start_label_timer(timer, cx);
    }

    fn press_labels(&mut self, pressed: bool, cx: &mut Context<Self>) {
        let timer = self.label_list.press_labels(pressed);
        self.start_label_timer(timer, cx);
    }

    fn point_label_list(&mut self, hovered: bool, cx: &mut Context<Self>) {
        let timer = self.label_list.point_list(hovered);
        self.start_label_timer(timer, cx);
    }

    fn start_label_timer(&mut self, timer: Timer, cx: &mut Context<Self>) {
        self.label_list_timer = match timer {
            Timer::Open => Some(Self::change_labels_after(
                OPEN_DELAY,
                LabelList::show_pointed,
                cx,
            )),
            Timer::Close => Some(Self::change_labels_after(
                CLOSE_DELAY,
                LabelList::close_unless_held,
                cx,
            )),
            Timer::Stop => None,
        };
    }

    fn change_labels_after(
        delay: Duration,
        change: fn(&mut LabelList),
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn(async move |view, cx| {
            cx.background_executor().timer(delay).await;
            view.update(cx, |view, cx| {
                change(&mut view.label_list);
                cx.notify();
            })
            .ok();
        })
    }

    fn dismiss_label_list(&mut self, cx: &mut Context<Self>) {
        if self.label_list.shown().is_some() {
            cx.notify();
        }
        self.label_list.dismiss();
        self.label_list_timer = None;
    }

    fn open_label_menu(
        &mut self,
        label: RefLabel,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous_focus = match &self.label_menu {
            Some(open) => open.previous_focus.clone(),
            None => window.focused(cx),
        };
        let store = self.store.clone();
        let focus = self.focus_handle.clone();
        let menu = PopupMenu::build(window, cx, move |menu, window, cx| {
            label_menu(menu.action_context(focus), &store, &label, window, cx)
        });
        menu.focus_handle(cx).focus(window, cx);
        let dismissed = cx.subscribe_in(&menu, window, |view, _, _: &DismissEvent, window, cx| {
            view.close_label_menu(window, cx)
        });
        self.label_menu = Some(LabelMenu {
            menu,
            position,
            previous_focus,
            _dismissed: dismissed,
        });
        let timer = self.label_list.set_menu_open(true);
        self.start_label_timer(timer, cx);
        cx.notify();
    }

    fn close_label_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let previous_focus = self.label_menu.take().and_then(|menu| menu.previous_focus);
        if let Some(previous_focus) = previous_focus
            && self.focus_handle.is_focused(window)
        {
            previous_focus.focus(window, cx);
        }
        let timer = self.label_list.set_menu_open(false);
        self.start_label_timer(timer, cx);
        cx.notify();
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let needs_more = {
            let snapshot = self.store.read(cx).snapshot();
            snapshot.has_more && range.end + LOAD_MORE_MARGIN >= snapshot.rows.len()
        };
        if needs_more {
            let store = self.store.clone();
            cx.defer(move |cx| store.update(cx, |store, cx| store.load_more(cx)));
        }

        let cx = &*cx;
        let palette = Palette::of(cx);
        let store = self.store.read(cx);
        let snapshot = store.snapshot();
        let selected = store.selected_index();
        let search = store.search();
        let current_time = now();
        let row_width = self
            .scroll_handle
            .0
            .borrow()
            .last_item_size
            .map_or(Pixels::MAX, |size| size.item.width);
        let layout = RowLayout::fit(snapshot.lane_count, row_width);
        let moved = self.label_list.shown().is_some_and(|shown| {
            snapshot.rows.get(shown.index).and_then(HistoryRow::id) != Some(shown.commit.as_str())
        });
        if moved {
            self.label_list.dismiss();
            self.label_list_timer = None;
        }
        let listed = self.label_list.shown().map(|shown| shown.index);
        let list_room = window.viewport_size().height - px(WINDOW_MARGIN * 2.);
        range
            .filter_map(|index| {
                let row = snapshot.rows.get(index)?;
                let mut content = RowContent::new(snapshot, index, current_time);
                content.selected = selected == Some(index);
                content.dimmed =
                    search.is_active() && !row.id().is_some_and(|id| search.contains(id));
                content.list_room = (listed == Some(index)).then_some(list_room);
                Some(self.render_row(row, content, layout, &palette, cx))
            })
            .collect()
    }

    fn render_row(
        &self,
        row: &HistoryRow,
        content: RowContent,
        layout: RowLayout,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let index = content.index;
        let selected = content.selected;
        let listed = content.list_room.is_some();
        let lane_color = palette.lane(content.graph.lane);
        let graph_width = layout.column.width;
        let labels =
            self.render_labels(row, &content, layout.labels_width, lane_color, palette, cx);
        let painter = RowPainter {
            graph: content.graph,
            node: content.node,
            palette: *palette,
            column: layout.column,
            graph_left: layout.labels_width,
            connector_left: (!content.labels.is_empty()).then_some(px(8.)),
            selected,
        };
        let menu_row = row.clone();
        let menu_store = self.store.clone();
        let message_color = match row {
            HistoryRow::Commit { .. } if selected => palette.text_strong,
            HistoryRow::Commit { .. } => palette.text,
            _ => palette.text_muted,
        };

        h_flex()
            .id(("commit-row", index))
            .group("commit-row")
            .relative()
            .h(px(ROW_HEIGHT))
            .w_full()
            .cursor_pointer()
            .when(content.starts_period && index > 0, |row| {
                row.border_t_1().border_color(palette.hover)
            })
            .when(content.dimmed, |row| row.opacity(UNMATCHED_OPACITY))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| painter.paint(bounds, window),
                )
                .absolute()
                .top_0()
                .left_0()
                .h_full()
                .w(layout.labels_width + graph_width),
            )
            .child(labels)
            .child(div().w(graph_width).h_full().flex_shrink_0())
            .child(
                h_flex()
                    .flex_1()
                    .h(px(ROW_HEIGHT - BAND_INSET * 2.))
                    .min_w_0()
                    .pl_2()
                    .pr_3()
                    .gap_2()
                    .border_l_2()
                    .border_color(lane_color)
                    .text_sm()
                    .text_color(message_color)
                    .when(selected, |cell| cell.bg(palette.selection))
                    .when(!selected && listed, |cell| cell.bg(palette.hover))
                    .when(!selected, |cell| {
                        cell.group_hover("commit-row", |cell| cell.bg(palette.hover))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(SUMMARY_MIN_WIDTH))
                            .when(content.changes.is_some(), |summary| summary.min_w_0())
                            .truncate()
                            .child(content.summary),
                    )
                    .children(
                        content
                            .changes
                            .map(|changes| render_change_counts(changes, palette)),
                    )
                    .when(layout.shows_time, |cell| {
                        cell.child(
                            div()
                                .w(px(TIME_WIDTH))
                                .flex_shrink_0()
                                .truncate()
                                .text_right()
                                .text_color(palette.text_muted)
                                .children(content.starts_period.then_some(content.period)),
                        )
                    }),
            )
            .on_click(cx.listener(move |view, _, window, cx| view.select_row(index, window, cx)))
            .context_menu(move |menu, window, cx| match &menu_row {
                HistoryRow::WorkingTree => working_tree_menu(menu, &menu_store),
                HistoryRow::Commit { commit, .. } => {
                    commit_menu(menu, &menu_store, commit, window, cx)
                }
                HistoryRow::Stash { stash, .. } => stash_menu(menu, &menu_store, stash),
            })
            .into_any_element()
    }

    fn render_labels(
        &self,
        row: &HistoryRow,
        content: &RowContent,
        width: Pixels,
        lane_color: Hsla,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let cell = h_flex()
            .w(width)
            .h_full()
            .flex_shrink_0()
            .pl_2()
            .overflow_hidden();
        let (Some(first), Some(commit)) = (content.labels.first(), row.id()) else {
            return cell;
        };
        let index = content.index;
        let pointed = LabelRow {
            index,
            commit: commit.to_string(),
        };
        let others = content.labels.len() - 1;
        cell.child(
            h_flex()
                .id(("labels", index))
                .relative()
                .min_w_0()
                .gap_1()
                .child(render_label(index, first, lane_color, palette, &self.store))
                .when(others > 0, |labels| {
                    labels.child(render_more_labels(others, lane_color, palette))
                })
                .on_hover(cx.listener(move |view, hovered: &bool, _, cx| {
                    view.point_labels(pointed.clone(), *hovered, cx)
                }))
                .on_any_mouse_down(cx.listener(|view, _, _, cx| view.press_labels(true, cx)))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|view, _, _, cx| view.press_labels(false, cx)),
                )
                .children(content.list_room.map(|room| {
                    self.render_label_list(index, &content.labels, lane_color, palette, room, cx)
                })),
        )
    }

    fn render_label_list(
        &self,
        index: usize,
        labels: &[RefLabel],
        lane_color: Hsla,
        palette: &Palette,
        room: Pixels,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let fits = label_list_height(labels.len()) <= room;
        let inset = px(LABEL_LIST_INSET);
        let list = v_flex()
            .id("label-list")
            .items_start()
            .p(px(LABEL_LIST_PADDING))
            .gap(px(LABEL_LIST_GAP))
            .rounded_md()
            .border_1()
            .border_color(palette.raised)
            .bg(palette.canvas)
            .shadow_md()
            .map(|list| {
                if fits {
                    list.block_mouse_except_scroll()
                } else {
                    list.occlude().max_h(room).overflow_y_scroll()
                }
            })
            .on_hover(
                cx.listener(|view, hovered: &bool, _, cx| view.point_label_list(*hovered, cx)),
            )
            .on_mouse_down_out(cx.listener(|view, _, _, cx| view.dismiss_label_list(cx)))
            .children(labels.iter().enumerate().map(|(position, label)| {
                self.render_listed_label(index, position, label, lane_color, palette, cx)
            }));
        div().absolute().top_0().left_0().child(
            deferred(
                anchored()
                    .offset(point(-inset, -inset))
                    .snap_to_window_with_margin(px(WINDOW_MARGIN))
                    .child(list),
            )
            .with_priority(LABEL_LIST_PRIORITY),
        )
    }

    fn render_listed_label(
        &self,
        index: usize,
        position: usize,
        label: &RefLabel,
        lane_color: Hsla,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let menu_label = label.clone();
        label_chip(
            ("listed-label", position),
            label,
            lane_color,
            palette,
            &self.store,
        )
        .max_w(px(LABEL_LIST_MAX_WIDTH))
        .on_click(cx.listener(move |view, _, window, cx| view.select_row(index, window, cx)))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                view.open_label_menu(menu_label.clone(), event.position, window, cx)
            }),
        )
    }
}

impl Focusable for GraphView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for GraphView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let store = self.store.read(cx);
        let count = store.snapshot().rows.len();
        if count == 0 {
            let message = if store.is_loading() {
                "Loading the history"
            } else {
                "This repository has no commits yet"
            };
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .bg(palette.canvas)
                .text_color(palette.text_muted)
                .child(message)
                .into_any_element();
        }

        div()
            .id("commit-graph")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(palette.canvas)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_scroll(cx.listener(|view, _: &ScrollEvent, _, cx| view.dismiss_label_list(cx)))
            .child(
                uniform_list("commit-rows", count, cx.processor(Self::render_rows))
                    .track_scroll(&self.scroll_handle)
                    .size_full(),
            )
            .vertical_scrollbar(&self.scroll_handle)
            .when(self.search_is_open, |graph| {
                graph.child(self.render_search(&palette, cx))
            })
            .children(self.label_menu.as_ref().map(|menu| menu.render(window)))
            .into_any_element()
    }
}

impl LabelMenu {
    fn render(&self, window: &Window) -> impl IntoElement + use<> {
        let size = window.bounds().size;
        deferred(
            anchored().child(
                div()
                    .w(size.width)
                    .h(size.height)
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .child(
                        anchored()
                            .position(self.position)
                            .snap_to_window_with_margin(px(WINDOW_MARGIN))
                            .child(self.menu.clone()),
                    ),
            ),
        )
        .with_priority(POPUP_PRIORITY)
    }
}

#[derive(Clone, Copy)]
struct RowLayout {
    labels_width: Pixels,
    column: GraphColumn,
    shows_time: bool,
}

impl RowLayout {
    fn fit(lane_count: usize, row_width: Pixels) -> Self {
        let room = row_width - px(MESSAGE_MIN_WIDTH);
        let full_graph_width = GraphColumn::new(lane_count, Pixels::MAX).width;
        let labels_width = (room - full_graph_width).clamp(px(LABELS_MIN_WIDTH), px(LABELS_WIDTH));
        let column = GraphColumn::new(lane_count, room - labels_width);
        let message_width = row_width - labels_width - column.width;
        Self {
            labels_width,
            column,
            shows_time: message_width >= px(MESSAGE_SPACING + SUMMARY_MIN_WIDTH + TIME_WIDTH),
        }
    }
}

struct ChangeCounts {
    modified: usize,
    added: usize,
    deleted: usize,
}

impl ChangeCounts {
    fn of(status: &WorkingStatus) -> Self {
        let mut paths: Vec<(&str, ChangeKind)> = status
            .staged
            .iter()
            .chain(&status.unstaged)
            .chain(&status.conflicted)
            .map(|change| (change.path.as_str(), change.kind))
            .collect();
        paths.sort_by_key(|(path, _)| *path);
        paths.dedup_by_key(|(path, _)| *path);
        let count = |matches: fn(ChangeKind) -> bool| {
            paths.iter().filter(|(_, kind)| matches(*kind)).count()
        };
        Self {
            added: count(|kind| matches!(kind, ChangeKind::Added | ChangeKind::Untracked)),
            deleted: count(|kind| kind == ChangeKind::Deleted),
            modified: count(|kind| {
                !matches!(
                    kind,
                    ChangeKind::Added | ChangeKind::Untracked | ChangeKind::Deleted
                )
            }),
        }
    }
}

struct RowContent {
    index: usize,
    selected: bool,
    dimmed: bool,
    graph: GraphRow,
    node: NodeKind,
    labels: Vec<RefLabel>,
    list_room: Option<Pixels>,
    summary: SharedString,
    changes: Option<ChangeCounts>,
    period: SharedString,
    starts_period: bool,
}

impl RowContent {
    fn new(snapshot: &Snapshot, index: usize, current_time: i64) -> Self {
        let row = &snapshot.rows[index];
        let graph = snapshot.graph.get(index).cloned().unwrap_or_default();
        let period_of = |row: &HistoryRow| {
            row.commit()
                .map(|commit| relative_time(current_time, commit.commit_time))
        };
        let period = period_of(row);
        let previous = index
            .checked_sub(1)
            .and_then(|previous| snapshot.rows.get(previous))
            .and_then(period_of);
        let (node, labels, summary, changes) = match row {
            HistoryRow::WorkingTree => (
                NodeKind::WorkingTree,
                Vec::new(),
                WORKING_TREE_TITLE.into(),
                Some(ChangeCounts::of(&snapshot.status)),
            ),
            HistoryRow::Commit { commit, labels } => {
                let node = if commit.is_merge() {
                    NodeKind::Merge
                } else {
                    NodeKind::Author(commit.author_email.clone().into())
                };
                (node, labels.clone(), commit.summary.clone().into(), None)
            }
            HistoryRow::Stash { stash, .. } => (
                NodeKind::Stash,
                Vec::new(),
                stash.message.clone().into(),
                None,
            ),
        };
        Self {
            index,
            selected: false,
            dimmed: false,
            graph,
            node,
            labels,
            list_room: None,
            summary,
            changes,
            starts_period: period.is_some() && period != previous,
            period: period.unwrap_or_default().into(),
        }
    }
}

fn render_label(
    index: usize,
    label: &RefLabel,
    lane_color: Hsla,
    palette: &Palette,
    store: &Entity<RepositoryStore>,
) -> impl IntoElement + use<> {
    let chip =
        label_chip(("label", index), label, lane_color, palette, store).max_w(px(LABEL_MAX_WIDTH));
    if label.kind == RefLabelKind::DetachedHead {
        return chip.into_any_element();
    }
    let menu_store = store.clone();
    let menu_label = label.clone();
    chip.context_menu(move |menu, window, cx| {
        label_menu(menu, &menu_store, &menu_label, window, cx)
    })
    .into_any_element()
}

fn label_chip(
    id: impl Into<ElementId>,
    label: &RefLabel,
    lane_color: Hsla,
    palette: &Palette,
    store: &Entity<RepositoryStore>,
) -> Stateful<Div> {
    let amount = if label.is_current { 0.5 } else { 0.25 };
    let text_color = if label.is_current {
        palette.text_strong
    } else {
        palette.text
    };
    let activated_store = store.clone();
    let activated_label = label.clone();
    let dragged = label.reference().map(|reference| DraggedReference {
        name: label.name.clone(),
        reference,
        is_local_branch: label.kind == RefLabelKind::Branch,
    });
    let chip = h_flex().id(id);
    let chip = match dragged {
        Some(dragged) => with_reference_drop(chip, store, dragged, palette.drop_target),
        None => chip,
    };
    chip.h(px(LABEL_HEIGHT))
        .min_w_0()
        .px_1p5()
        .cursor_pointer()
        .gap_1()
        .rounded_sm()
        .bg(mix(palette.canvas, lane_color, amount))
        .text_sm()
        .text_color(text_color)
        .when(label.is_current, |chip| {
            chip.child(Icon::new(IconName::Check).xsmall())
        })
        .child(div().truncate().child(label.name.clone()))
        .children(
            trailing_icons(label)
                .into_iter()
                .map(|icon| render_chip_icon(icon, &label.remotes)),
        )
        .on_click(move |event: &ClickEvent, _, cx| {
            if event.click_count() > 1 {
                activate_label(&activated_store, &activated_label, cx);
            }
        })
}

fn render_chip_icon(icon: IconName, remotes: &[String]) -> AnyElement {
    if icon != IconName::Cloud {
        return Icon::new(icon).xsmall().into_any_element();
    }
    let tooltip: SharedString = remotes_tooltip(remotes).into();
    div()
        .id("remotes")
        .child(Icon::new(icon).xsmall())
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .into_any_element()
}

fn render_more_labels(
    count: usize,
    lane_color: Hsla,
    palette: &Palette,
) -> impl IntoElement + use<> {
    h_flex()
        .h(px(LABEL_HEIGHT))
        .px_1()
        .flex_shrink_0()
        .rounded_sm()
        .bg(mix(palette.canvas, lane_color, 0.25))
        .text_sm()
        .text_color(palette.text)
        .child(format!("+{count}"))
}

fn label_list_height(count: usize) -> Pixels {
    let gaps = count.saturating_sub(1) as f32 * LABEL_LIST_GAP;
    px(count as f32 * LABEL_HEIGHT + gaps + LABEL_LIST_INSET * 2.)
}

fn activate_label(store: &Entity<RepositoryStore>, label: &RefLabel, cx: &mut App) {
    let references = store.read(cx).snapshot().references.clone();
    store.update(cx, |store, cx| match label.kind {
        RefLabelKind::Branch if !label.is_current => store.checkout_branch(label.name.clone(), cx),
        RefLabelKind::RemoteBranch => {
            if let Some(branch) = references
                .remote_branches
                .into_iter()
                .find(|branch| branch.full_name() == label.name)
            {
                store.checkout_remote_branch(branch, cx);
            }
        }
        _ => {}
    });
}

fn label_menu(
    menu: PopupMenu,
    store: &Entity<RepositoryStore>,
    label: &RefLabel,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let references = store.read(cx).snapshot().references.clone();
    match label.kind {
        RefLabelKind::Branch => {
            let branch = references
                .branches
                .iter()
                .find(|branch| branch.name == label.name);
            match branch {
                Some(branch) => branch_menu(menu, store, branch, window, cx),
                None => menu,
            }
        }
        RefLabelKind::RemoteBranch => {
            let branch = references
                .remote_branches
                .iter()
                .find(|branch| branch.full_name() == label.name);
            match branch {
                Some(branch) => remote_branch_menu(menu, store, branch, window, cx),
                None => menu,
            }
        }
        RefLabelKind::Tag => {
            let tag = references.tags.iter().find(|tag| tag.name == label.name);
            match tag {
                Some(tag) => tag_menu(menu, store, tag, window, cx),
                None => menu,
            }
        }
        RefLabelKind::DetachedHead => {
            let snapshot = store.read(cx).snapshot();
            let head = snapshot
                .rows
                .iter()
                .filter_map(HistoryRow::commit)
                .find(|commit| snapshot.head_id.as_ref() == Some(&commit.id))
                .cloned();
            match head {
                Some(commit) => commit_menu(menu, store, &commit, window, cx),
                None => menu,
            }
        }
    }
}

fn render_change_counts(changes: ChangeCounts, palette: &Palette) -> impl IntoElement + use<> {
    let count = |icon: IconName, count: usize, color: Hsla| {
        (count > 0).then(|| {
            h_flex()
                .gap_1()
                .text_color(color)
                .child(Icon::new(icon).xsmall())
                .child(count.to_string())
        })
    };
    h_flex()
        .gap_3()
        .flex_shrink_0()
        .children(count(IconName::Pencil, changes.modified, palette.modified))
        .children(count(IconName::Plus, changes.added, palette.added))
        .children(count(IconName::Minus, changes.deleted, palette.danger))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_panel_keeps_the_full_labels_and_graph_columns() {
        let layout = RowLayout::fit(8, px(1200.));

        assert_eq!(layout.labels_width, px(LABELS_WIDTH));
        assert_eq!(layout.column.width, GraphColumn::new(8, Pixels::MAX).width);
    }

    #[test]
    fn a_narrow_panel_shrinks_the_labels_before_the_graph_and_the_messages() {
        let layout = RowLayout::fit(8, px(394.));

        assert!(layout.labels_width < px(LABELS_WIDTH));
        assert_eq!(layout.column.width, GraphColumn::new(8, Pixels::MAX).width);
        assert!(layout.labels_width + layout.column.width + px(MESSAGE_MIN_WIDTH) <= px(394.));
    }

    #[test]
    fn dates_show_only_where_they_fit_whole_next_to_the_shortest_message() {
        assert!(!RowLayout::fit(8, px(394.)).shows_time);
        assert!(RowLayout::fit(8, px(1200.)).shows_time);
    }

    #[test]
    fn messages_keep_their_room_in_any_panel_wide_enough_for_the_narrowest_graph() {
        for lane_count in 1..=30 {
            for row_width in (300..1600).step_by(10) {
                let row_width = px(row_width as f32);
                let layout = RowLayout::fit(lane_count, row_width);
                let message_width = row_width - layout.labels_width - layout.column.width;

                assert!(layout.labels_width >= px(LABELS_MIN_WIDTH));
                assert!(
                    layout.labels_width + layout.column.width + px(MESSAGE_MIN_WIDTH) <= row_width
                );
                assert!(
                    !layout.shows_time
                        || message_width >= px(MESSAGE_SPACING + SUMMARY_MIN_WIDTH + TIME_WIDTH)
                );
            }
        }
    }
}
