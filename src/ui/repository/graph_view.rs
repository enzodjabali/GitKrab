use std::ops::Range;
use std::sync::{Arc, Weak};
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::POPUP_PRIORITY;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Anchor, AnyElement, App, AppContext, ClickEvent, Context, DismissEvent, DispatchPhase, Div,
    DragMoveEvent, ElementId, Empty, Entity, EntityId, FocusHandle, Focusable, HitboxBehavior,
    Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseUpEvent,
    ParentElement, Pixels, Point, Render, RenderImage, ScrollEvent, ScrollStrategy, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Subscription, Task, UniformListScrollHandle,
    Window, anchored, canvas, deferred, div, point, px, uniform_list,
};

use crate::avatars::{AuthorOrigin, AvatarStore, Forge};
use crate::git::{ChangeKind, Commit, WorkingStatus};
use crate::graph::GraphRow;
use crate::history::{HistoryRow, RefLabel, RefLabelKind, Snapshot};
use crate::settings::{Preferences, SettingsStore};
use crate::theme::{Palette, mix};
use crate::time::{now, relative_time, relative_time_changes_at};
use crate::ui::clickable::Clickable;
use crate::ui::repository::date_refresh::{DateRefresh, is_scrolled_past};
use crate::ui::repository::graph_canvas::{
    BAND_INSET, Connector, GraphColumn, NODE_AVATAR_DIAMETER, NODE_DIAMETER, NodeKind, ROW_HEIGHT,
    RowPainter, Segment, lanes_width,
};
use crate::ui::repository::label_list::{
    LabelList, LabelRow, Pending, remotes_tooltip, trailing_icons,
};
use crate::ui::repository::menus::{
    branch_menu, commit_menu, remote_branch_menu, stash_menu, tag_menu, working_tree_menu,
};
use crate::ui::repository::presence::{Appearance, Presented};
use crate::ui::repository::reference_drop::{DraggedReference, with_reference_drop};
use crate::ui::repository::saved_width;
use crate::ui::repository::store::{RepositoryStore, StoreEvent};

const LABELS_WIDTH: f32 = 200.;
const LABELS_MIN_WIDTH: f32 = 48.;
const LABELS_MAX_WIDTH: f32 = 600.;
const GRAPH_DEFAULT_MIN_LANES: usize = 4;
const GRAPH_DEFAULT_MAX_LANES: usize = 12;
const GRAPH_MAX_WIDTH: f32 = 2400.;
const MESSAGE_MIN_WIDTH: f32 = 150.;
const HEADER_HEIGHT: f32 = 24.;
const SEPARATOR_GRAB_WIDTH: f32 = 9.;
const CONNECTOR_LEFT: f32 = 8.;
const LABEL_HEIGHT: f32 = ROW_HEIGHT - BAND_INSET * 2.;
const TIME_WIDTH: f32 = 110.;
const DATE_HEIGHT: f32 = 18.;
const DATE_RIGHT: f32 = 12.;
const LIST_TOP_INSET: f32 = DATE_HEIGHT / 2. + 1.;
const SCROLLBAR_HEIGHT: f32 = 10.;
const SCROLLBAR_THUMB_HEIGHT: f32 = 6.;
const SCROLLBAR_IDLE_AMOUNT: f32 = 0.45;
const SCROLLBAR_ACTIVE_AMOUNT: f32 = 0.75;
const SCROLL_STEP: f32 = 22.;
const SUMMARY_FIELD_WIDTH: f32 = 100.;
const SUMMARY_FIELD_WIDE: f32 = 300.;
const SUMMARY_FIELD_MIN_WIDTH: f32 = 60.;
const SUMMARY_FIELD_SHADE: f32 = 0.5;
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
const LABEL_LIST_INSET: f32 = 1.;
const LABEL_LIST_GAP: f32 = 1.;
const LABEL_LIST_PRIORITY: usize = 1;
const WINDOW_MARGIN: f32 = 8.;

pub struct GraphView {
    store: Entity<RepositoryStore>,
    scroll_handle: UniformListScrollHandle,
    focus_handle: FocusHandle,
    search_input: Entity<InputState>,
    search_is_open: bool,
    search_bar: Presented<SearchResults>,
    pending_search: Option<Task<()>>,
    search_waiting: bool,
    label_list: LabelList,
    label_list_change: Option<Task<()>>,
    label_menu: Option<LabelMenu>,
    layout: Option<RowLayout>,
    resize: Option<ColumnResize>,
    lane_position: f32,
    thumb_drag: Option<ThumbDrag>,
    summary_input: Entity<InputState>,
    date_refresh: DateRefresh,
    rows: PreparedRows,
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
        let summary_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(WORKING_TREE_TITLE));
        let subscriptions = vec![
            cx.subscribe(&search_input, Self::on_search_input),
            cx.subscribe(&summary_input, Self::on_summary_input),
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe_in(&store, window, Self::on_store_event),
        ];
        let rows = PreparedRows::new(store.read(cx).shared_snapshot(), now());
        Self {
            store,
            scroll_handle: UniformListScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            search_input,
            search_is_open: false,
            search_bar: Presented::default(),
            pending_search: None,
            search_waiting: false,
            label_list: LabelList::default(),
            label_list_change: None,
            label_menu: None,
            layout: None,
            resize: None,
            lane_position: 0.,
            thumb_drag: None,
            summary_input,
            date_refresh: DateRefresh::default(),
            rows,
            _subscriptions: subscriptions,
        }
    }

    fn on_store_event(
        &mut self,
        store: &Entity<RepositoryStore>,
        event: &StoreEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            StoreEvent::Revealed => {
                if let Some(index) = store.read(cx).selected_index() {
                    self.scroll_handle
                        .scroll_to_item(index, ScrollStrategy::Center);
                    cx.notify();
                }
            }
            StoreEvent::SummaryChanged => {
                let summary = store.read(cx).commit_summary().to_string();
                if self.summary_input.read(cx).value() != summary {
                    self.summary_input
                        .update(cx, |input, cx| input.set_value(summary, window, cx));
                }
            }
            StoreEvent::Committed if self.summary_input.focus_handle(cx).is_focused(window) => {
                self.focus_handle.focus(window, cx);
            }
            _ => {}
        }
    }

    fn on_summary_input(
        &mut self,
        input: Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                let summary = input.read(cx).value().to_string();
                self.store
                    .update(cx, |store, cx| store.set_commit_summary(summary, cx));
            }
            InputEvent::PressEnter { .. } => {
                self.store.update(cx, |store, cx| store.request_commit(cx));
            }
            _ => {}
        }
    }

    fn on_summary_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "escape" {
            self.focus_handle.focus(window, cx);
            cx.stop_propagation();
        }
    }

    fn render_summary_field(
        &self,
        index: usize,
        focused: bool,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let in_use = focused || !self.summary_input.read(cx).value().is_empty();
        let width = if in_use {
            SUMMARY_FIELD_WIDE
        } else {
            SUMMARY_FIELD_WIDTH
        };
        div()
            .id("working-tree-summary")
            .w(px(width))
            .min_w(px(SUMMARY_FIELD_MIN_WIDTH))
            .h(px(LABEL_HEIGHT))
            .rounded_sm()
            .bg(palette.separator.opacity(SUMMARY_FIELD_SHADE))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, _, cx| {
                    view.store
                        .update(cx, |store, cx| store.select_row(index, cx));
                    cx.stop_propagation();
                }),
            )
            .on_key_down(cx.listener(Self::on_summary_key_down))
            .child(
                Input::new(&self.summary_input)
                    .appearance(false)
                    .small()
                    .h_full(),
            )
            .into_any_element()
    }

    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reopened = !self.search_is_open;
        self.search_is_open = true;
        self.search_input.update(cx, |input, cx| {
            if reopened {
                input.set_value("", window, cx);
            }
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_is_open = false;
        self.pending_search = None;
        self.search_waiting = false;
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
                cx.notify();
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

    fn search_results(&self, cx: &App) -> SearchResults {
        let search = self.store.read(cx).search();
        SearchResults {
            waiting: self.search_waiting || search.is_running(),
            active: search.is_active(),
            current: search.current(),
            count: search.count(),
        }
    }

    fn render_search(
        &self,
        results: SearchResults,
        appearance: Appearance,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let has_matches = results.has_matches();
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
            .when(!appearance.leaving, |bar| {
                bar.on_key_down(cx.listener(Self::on_search_key_down))
            })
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
                    .child(results.position()),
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
            .child(appearance.drop_in(bar, cx.theme().motion_tokens().distance_short))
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
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.summary_input.focus_handle(cx).is_focused(window) {
            return;
        }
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
        let pending = self.label_list.point_labels(row, hovered);
        self.schedule_label_change(pending, cx);
    }

    fn press_labels(&mut self, pressed: bool, cx: &mut Context<Self>) {
        let pending = self.label_list.press_labels(pressed);
        self.schedule_label_change(pending, cx);
    }

    fn point_label_list(&mut self, hovered: bool, cx: &mut Context<Self>) {
        let pending = self.label_list.point_list(hovered);
        self.schedule_label_change(pending, cx);
    }

    fn schedule_label_change(&mut self, pending: Pending, cx: &mut Context<Self>) {
        let change: fn(&mut LabelList) = match pending {
            Pending::Open => LabelList::show_pointed,
            Pending::Close => LabelList::close_unless_held,
            Pending::Stop => {
                self.label_list_change = None;
                return;
            }
        };
        self.label_list_change = Some(cx.spawn(async move |view, cx| {
            view.update(cx, |view, cx| {
                change(&mut view.label_list);
                cx.notify();
            })
            .ok();
        }));
    }

    fn dismiss_label_list(&mut self, cx: &mut Context<Self>) {
        if self.label_list.shown().is_some() {
            cx.notify();
        }
        self.label_list.dismiss();
        self.label_list_change = None;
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
        let pending = self.label_list.set_menu_open(true);
        self.schedule_label_change(pending, cx);
        cx.notify();
    }

    fn close_label_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let previous_focus = self.label_menu.take().and_then(|menu| menu.previous_focus);
        if let Some(previous_focus) = previous_focus
            && self.focus_handle.is_focused(window)
        {
            previous_focus.focus(window, cx);
        }
        let pending = self.label_list.set_menu_open(false);
        self.schedule_label_change(pending, cx);
        cx.notify();
    }

    fn row_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> RowLayout {
        if let Some(layout) = self.layout
            && layout.row_width == self.row_width()
        {
            return layout;
        }
        let layout = self.fit_layout(cx);
        self.layout = Some(layout);
        cx.on_next_frame(window, |_, _, cx| cx.notify());
        layout
    }

    fn prepare_rows(&mut self, current_time: i64, cx: &App) {
        let snapshot = self.store.read(cx).shared_snapshot();
        if !self.rows.were_prepared_for(snapshot) {
            self.rows = PreparedRows::new(snapshot, current_time);
        } else if !self.rows.dates.read_the_same_at(current_time) {
            self.rows.dates = RowDates::new(&snapshot.rows, current_time);
        }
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

        let layout = self.row_layout(window, cx);
        let current_time = now();
        self.prepare_rows(current_time, cx);

        let cx = &*cx;
        let palette = Palette::of(cx);
        let store = self.store.read(cx);
        let selected = store.selected_index();
        let search = store.search();
        let rows = &self.rows;
        let snapshot = store.shared_snapshot();
        if !is_scrolled_past(&range, &self.scroll_handle, ROW_HEIGHT) {
            let next_period_change = (range.start.saturating_sub(1)..range.end)
                .filter_map(|index| snapshot.rows.get(index)?.commit())
                .map(|commit| relative_time_changes_at(current_time, commit.commit_time))
                .min();
            self.date_refresh.notify_at(next_period_change, cx);
        }
        let moved = self.label_list.shown().is_some_and(|shown| {
            snapshot.rows.get(shown.index).and_then(HistoryRow::id) != Some(shown.commit.as_str())
        });
        if moved {
            self.label_list.dismiss();
            self.label_list_change = None;
        }
        let listed = self.label_list.shown().map(|shown| shown.index);
        let list_room = window.viewport_size().height - px(WINDOW_MARGIN * 2.);
        let summary_focused = self.summary_input.focus_handle(cx).is_focused(window);
        range
            .filter_map(|index| {
                let row = snapshot.rows.get(index)?;
                let avatar = match row {
                    HistoryRow::Commit { commit, .. } if !commit.is_merge() => {
                        let origin = AuthorOrigin {
                            forge: rows.forge.as_ref(),
                            commit: &commit.id,
                        };
                        AvatarStore::for_author(
                            &commit.author_email,
                            Some(origin),
                            NODE_AVATAR_DIAMETER,
                            cx,
                        )
                    }
                    _ => None,
                };
                let content = RowContent {
                    snapshot,
                    index,
                    row,
                    selected: selected == Some(index),
                    dimmed: search.is_active() && !row.id().is_some_and(|id| search.contains(id)),
                    list_room: (listed == Some(index)).then_some(list_room),
                    dotted: rows.working_line.and_then(|line| line.segment(index)),
                    avatar,
                    changes: rows
                        .changes
                        .filter(|_| matches!(row, HistoryRow::WorkingTree)),
                    period: rows.dates.period_starting_at(index),
                };
                let summary_field = matches!(row, HistoryRow::WorkingTree)
                    .then(|| self.render_summary_field(index, summary_focused, &palette, cx));
                Some(self.render_row(content, summary_field, layout, &palette, cx))
            })
            .collect()
    }

    fn render_row(
        &self,
        content: RowContent,
        summary_field: Option<AnyElement>,
        layout: RowLayout,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let index = content.index;
        let row = content.row;
        let selected = content.selected;
        let listed = content.list_room.is_some();
        let snapshot = content.snapshot;
        let lane = snapshot.graph.get(index).map_or(0, GraphRow::lane);
        let lane_color = palette.lane(lane);
        let author = row.commit().map(|_| {
            let (node_x, _) = layout.column.node_x(lane);
            layout.labels_width + node_x - px(NODE_DIAMETER / 2.)
        });
        let graph_width = layout.column.width;
        let labels = labels_of(row);
        let connector = (!labels.is_empty()).then(|| Connector {
            left: px(CONNECTOR_LEFT),
            strong: labels.iter().any(|label| label.is_current),
        });
        let rendered_labels =
            self.render_labels(&content, layout.labels_width, lane_color, palette, cx);
        let starts_period = content.period.is_some();
        let date = content
            .period
            .filter(|_| layout.shows_time)
            .map(|period| render_date(period, palette));
        let painted = snapshot.clone();
        let avatar = content.avatar;
        let row_palette = *palette;
        let dotted = content.dotted;
        let menu_rows = snapshot.clone();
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
            .when(content.dimmed, |row| row.opacity(UNMATCHED_OPACITY))
            .when(starts_period && index > 0, |row| {
                row.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(px(1.))
                        .bg(palette.hover),
                )
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let Some(row) = painted.rows.get(index) else {
                            return;
                        };
                        let no_lanes = GraphRow::default();
                        RowPainter {
                            graph: painted.graph.get(index).unwrap_or(&no_lanes),
                            node: node_kind(row, avatar.as_ref()),
                            palette: row_palette,
                            graph_left: layout.labels_width,
                            column: layout.column,
                            connector,
                            dotted,
                            selected,
                        }
                        .paint(bounds, window)
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .h_full()
                .w(layout.labels_width + graph_width),
            )
            .children(author.map(|left| {
                let authored = snapshot.clone();
                div()
                    .id(("author", index))
                    .absolute()
                    .top(px((ROW_HEIGHT - NODE_DIAMETER) / 2.))
                    .left(left)
                    .size(px(NODE_DIAMETER))
                    .rounded_full()
                    .tooltip(move |window, cx| {
                        let author = authored.rows.get(index).and_then(HistoryRow::commit);
                        Tooltip::new(author.map(author_tooltip).unwrap_or_default())
                            .build(window, cx)
                    })
            }))
            .child(rendered_labels)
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
                    .child(summary_field.unwrap_or_else(|| {
                        div()
                            .map(|summary| match content.changes {
                                Some(_) => summary.min_w_0(),
                                None => summary.flex_1().min_w(px(SUMMARY_MIN_WIDTH)),
                            })
                            .truncate()
                            .child(summary_of(row))
                            .into_any_element()
                    }))
                    .children(
                        content
                            .changes
                            .map(|changes| render_change_counts(changes, palette)),
                    ),
            )
            .children(date)
            .on_click(cx.listener(move |view, _, window, cx| view.select_row(index, window, cx)))
            .context_menu(move |menu, window, cx| match menu_rows.rows.get(index) {
                Some(HistoryRow::WorkingTree) => working_tree_menu(menu, &menu_store),
                Some(HistoryRow::Commit { commit, .. }) => {
                    commit_menu(menu, &menu_store, commit, window, cx)
                }
                Some(HistoryRow::Stash { stash, .. }) => stash_menu(menu, &menu_store, stash),
                None => menu,
            })
            .into_any_element()
    }

    fn render_labels(
        &self,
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
            .pr_2()
            .overflow_hidden();
        let labels = labels_of(content.row);
        let Some(first) = labels.first() else {
            return cell;
        };
        let index = content.index;
        let pointed_rows = content.snapshot.clone();
        let others = labels.len() - 1;
        cell.child(
            h_flex()
                .id(("labels", index))
                .relative()
                .min_w_0()
                .gap_1()
                .child(render_label(
                    RowLabel::new(content.snapshot, index, 0),
                    first,
                    lane_color,
                    palette,
                    &self.store,
                ))
                .when(others > 0, |labels| {
                    labels.child(
                        div()
                            .flex_shrink_0()
                            .when(content.list_room.is_some(), |counter| counter.invisible())
                            .child(render_more_labels(others, lane_color, palette)),
                    )
                })
                .on_hover(cx.listener(move |view, hovered: &bool, _, cx| {
                    let Some(commit) = pointed_rows.rows.get(index).and_then(HistoryRow::id) else {
                        return;
                    };
                    let pointed = LabelRow {
                        index,
                        commit: commit.to_string(),
                    };
                    view.point_labels(pointed, *hovered, cx)
                }))
                .on_any_mouse_down(cx.listener(|view, _, _, cx| view.press_labels(true, cx)))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|view, _, _, cx| view.press_labels(false, cx)),
                )
                .children(
                    content
                        .list_room
                        .map(|room| self.render_label_list(content, lane_color, palette, room, cx)),
                ),
        )
    }

    fn render_label_list(
        &self,
        content: &RowContent,
        lane_color: Hsla,
        palette: &Palette,
        room: Pixels,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let labels = labels_of(content.row);
        let fits = label_list_height(labels.len()) <= room;
        let inset = px(LABEL_LIST_INSET);
        let list = v_flex()
            .id("label-list")
            .gap(px(LABEL_LIST_GAP))
            .rounded_sm()
            .border_1()
            .border_color(lane_color)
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
                let listed = RowLabel::new(content.snapshot, content.index, position);
                self.render_listed_label(listed, label, lane_color, palette, cx)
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
        listed: RowLabel,
        label: &RefLabel,
        lane_color: Hsla,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let index = listed.index;
        let menu_label = listed.clone();
        label_chip(
            ("listed-label", listed.position),
            listed,
            label,
            lane_color,
            palette,
            &self.store,
            true,
        )
        .max_w(px(LABEL_LIST_MAX_WIDTH))
        .on_click(cx.listener(move |view, _, window, cx| view.select_row(index, window, cx)))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                if let Some(label) = menu_label.label() {
                    view.open_label_menu(label.clone(), event.position, window, cx)
                }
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

        let layout = self.fit_layout(cx);
        self.layout = Some(layout);
        let last_first_lane = layout.column.last_first_lane() as f32;
        self.lane_position = self.lane_position.min(last_first_lane);
        let scrollable = last_first_lane > 0.;
        let search_results = self.search_is_open.then(|| self.search_results(cx));
        let search_bar = self
            .search_bar
            .sample(search_results, window, cx)
            .map(|(results, appearance)| (*results, appearance));
        v_flex()
            .id("commit-graph")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(palette.canvas)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_scroll(cx.listener(|view, _: &ScrollEvent, _, cx| view.dismiss_label_list(cx)))
            .on_drag_move(cx.listener(Self::on_column_drag))
            .on_drag_move(cx.listener(Self::on_thumb_drag))
            .capture_any_mouse_up(
                cx.listener(|view, _: &MouseUpEvent, _, cx| view.finish_drags(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, _: &MouseUpEvent, _, cx| view.finish_drags(cx)),
            )
            .child(self.render_header(layout, &palette, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        uniform_list("commit-rows", count, cx.processor(Self::render_rows))
                            .track_scroll(&self.scroll_handle)
                            .pt(px(LIST_TOP_INSET))
                            .size_full(),
                    )
                    .vertical_scrollbar(&self.scroll_handle)
                    .when(scrollable, |list| {
                        list.child(self.render_lane_scrollbar(layout, &palette, cx))
                    })
                    .children(search_bar.map(|(results, appearance)| {
                        self.render_search(results, appearance, &palette, cx)
                    })),
            )
            .when(scrollable, |graph| {
                graph.child(self.render_lane_scroller(layout, cx))
            })
            .children(self.label_menu.as_ref().map(|menu| menu.render(window)))
            .into_any_element()
    }
}

impl GraphView {
    fn wanted_widths(&self, cx: &App) -> ColumnWidths {
        let lane_count = self.store.read(cx).snapshot().lane_count;
        let wanted = ColumnWidths::wanted(SettingsStore::preferences(cx), lane_count);
        match &self.resize {
            Some(resize) if resize.moved => wanted.with(resize.column, resize.width),
            _ => wanted,
        }
    }

    fn row_width(&self) -> Pixels {
        self.scroll_handle
            .0
            .borrow()
            .last_item_size
            .map_or(Pixels::MAX, |size| size.item.width)
    }

    fn fit_layout(&self, cx: &App) -> RowLayout {
        let lane_count = self.store.read(cx).snapshot().lane_count;
        let first_lane = self.lane_position.round() as usize;
        RowLayout::fit(
            self.wanted_widths(cx),
            lane_count,
            first_lane,
            self.row_width(),
        )
    }

    fn scroll_lanes(&mut self, distance: Pixels, cx: &mut Context<Self>) {
        let Some(layout) = self.layout else {
            return;
        };
        self.move_to_lane(layout.column.scrolled(self.lane_position, distance), cx);
    }

    fn move_to_lane(&mut self, position: f32, cx: &mut Context<Self>) {
        let moved = position.round() != self.lane_position.round();
        self.lane_position = position;
        if moved {
            cx.notify();
        }
    }

    fn start_thumb_drag(&mut self, x: Pixels) {
        if let Some(layout) = self.layout {
            let (left, _) = layout.column.scrollbar_thumb();
            self.thumb_drag = Some(ThumbDrag { start_x: x, left });
        }
    }

    fn on_thumb_drag(
        &mut self,
        event: &DragMoveEvent<LaneScrollDrag>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.drag(cx).0 != cx.entity_id() {
            return;
        }
        let (Some(drag), Some(layout)) = (self.thumb_drag.as_ref(), self.layout) else {
            return;
        };
        let left = drag.left + (event.event.position.x - drag.start_x);
        self.move_to_lane(layout.column.position_at_thumb(left), cx);
    }

    fn render_lane_scroller(&self, layout: RowLayout, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || !hitbox.is_hovered(window) {
                        return;
                    }
                    let delta = event.delta.pixel_delta(px(SCROLL_STEP));
                    if delta.x.abs() <= delta.y.abs() {
                        return;
                    }
                    view.update(cx, |view, cx| view.scroll_lanes(-delta.x, cx))
                        .ok();
                    cx.stop_propagation();
                });
            },
        )
        .absolute()
        .top_0()
        .bottom_0()
        .left(layout.labels_width)
        .w(layout.column.width)
    }

    fn render_lane_scrollbar(
        &self,
        layout: RowLayout,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let (left, width) = layout.column.scrollbar_thumb();
        let dragged = self.thumb_drag.is_some();
        let idle = mix(palette.canvas, palette.text_muted, SCROLLBAR_IDLE_AMOUNT);
        let active = mix(palette.canvas, palette.text_muted, SCROLLBAR_ACTIVE_AMOUNT);
        div()
            .absolute()
            .bottom_0()
            .left(layout.labels_width)
            .w(layout.column.width)
            .h(px(SCROLLBAR_HEIGHT))
            .child(
                div()
                    .id("lane-scrollbar")
                    .absolute()
                    .top(px((SCROLLBAR_HEIGHT - SCROLLBAR_THUMB_HEIGHT) / 2.))
                    .left(left)
                    .w(width)
                    .h(px(SCROLLBAR_THUMB_HEIGHT))
                    .rounded_full()
                    .bg(if dragged { active } else { idle })
                    .hover(move |thumb| thumb.bg(active))
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, event: &MouseDownEvent, _, cx| {
                            view.start_thumb_drag(event.position.x);
                            cx.stop_propagation();
                        }),
                    )
                    .on_drag(LaneScrollDrag(cx.entity_id()), |drag, _, _, cx| {
                        cx.stop_propagation();
                        cx.new(|_| drag.clone())
                    }),
            )
    }

    fn start_resize(&mut self, column: Column, x: Pixels) {
        let Some(layout) = self.layout else {
            return;
        };
        let width = layout.width_of(column);
        self.resize = Some(ColumnResize {
            column,
            start_x: x,
            start_width: width,
            width,
            moved: false,
        });
    }

    fn on_column_drag(
        &mut self,
        event: &DragMoveEvent<ColumnDrag>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.drag(cx).0 != cx.entity_id() {
            return;
        }
        let (Some(resize), Some(layout)) = (self.resize.as_mut(), self.layout) else {
            return;
        };
        let wanted = resize.start_width + (event.event.position.x - resize.start_x);
        let width = layout.resized(resize.column, wanted, event.bounds.size.width);
        if resize.moved && resize.width == width {
            return;
        }
        resize.width = width;
        resize.moved = true;
        cx.notify();
    }

    fn finish_drags(&mut self, cx: &mut Context<Self>) {
        if self.thumb_drag.take().is_some() {
            cx.notify();
        }
        let Some(resize) = self.resize.take() else {
            return;
        };
        if !resize.moved {
            return;
        }
        let width = Some(resize.width.as_f32().round() as u32);
        SettingsStore::update_preferences(cx, |preferences| match resize.column {
            Column::Labels => preferences.labels_column_width = width,
            Column::Graph => preferences.graph_column_width = width,
        });
        cx.notify();
    }

    fn render_header(
        &self,
        layout: RowLayout,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let font = cx.theme().mono_font_family.clone();
        let title = |title: &'static str| {
            div()
                .pl_2()
                .pr_1()
                .font_family(font.clone())
                .text_xs()
                .text_color(palette.text_muted)
                .truncate()
                .child(title)
        };
        h_flex()
            .id("graph-header")
            .relative()
            .flex_shrink_0()
            .w_full()
            .h(px(HEADER_HEIGHT))
            .bg(palette.panel)
            .child(title("BRANCH / TAG").w(layout.labels_width).flex_shrink_0())
            .child(title("GRAPH").w(layout.column.width).flex_shrink_0())
            .child(title("COMMIT MESSAGE").flex_1().min_w_0())
            .child(self.render_column_options(palette, cx))
            .child(self.render_separator(Column::Labels, layout.labels_width, palette, cx))
            .child(self.render_separator(
                Column::Graph,
                layout.labels_width + layout.column.width,
                palette,
                cx,
            ))
    }

    fn render_separator(
        &self,
        column: Column,
        left: Pixels,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let group: SharedString = column.separator_id().into();
        let resizing = self
            .resize
            .as_ref()
            .is_some_and(|resize| resize.moved && resize.column == column);
        let line_color = if resizing {
            palette.accent
        } else {
            palette.raised
        };
        let accent = palette.accent;
        div()
            .id(column.separator_id())
            .group(group.clone())
            .absolute()
            .top_0()
            .left(left - px((SEPARATOR_GRAB_WIDTH - 1.) / 2.))
            .w(px(SEPARATOR_GRAB_WIDTH))
            .h_full()
            .flex()
            .justify_center()
            .cursor_col_resize()
            .child(
                div()
                    .w(px(1.))
                    .h_full()
                    .bg(line_color)
                    .group_hover(group, move |line| line.bg(accent)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, event: &MouseDownEvent, _, cx| {
                    view.start_resize(column, event.position.x);
                    cx.stop_propagation();
                }),
            )
            .on_drag(ColumnDrag(cx.entity_id()), |drag, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| drag.clone())
            })
    }

    fn render_column_options(&self, palette: &Palette, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        Button::new("graph-columns")
            .ghost()
            .xsmall()
            .mr_1()
            .icon(Icon::new(IconName::Settings).text_color(palette.text_muted))
            .tooltip("Columns")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                let preferences = SettingsStore::preferences(cx);
                let resized = preferences.labels_column_width.is_some()
                    || preferences.graph_column_width.is_some();
                let fit_view = view.clone();
                menu.item(PopupMenuItem::new("Fit the graph to its lanes").on_click(
                    move |_, _, cx| {
                        fit_view
                            .update(cx, |view, cx| view.fit_graph_to_lanes(cx))
                            .ok();
                    },
                ))
                .item(
                    PopupMenuItem::new("Reset column widths")
                        .disabled(!resized)
                        .on_click(|_, _, cx| {
                            SettingsStore::update_preferences(cx, |preferences| {
                                preferences.labels_column_width = None;
                                preferences.graph_column_width = None;
                            });
                        }),
                )
            })
    }

    fn fit_graph_to_lanes(&mut self, cx: &mut Context<Self>) {
        let Some(layout) = self.layout else {
            return;
        };
        let lane_count = self.store.read(cx).snapshot().lane_count;
        let width = layout.resized(Column::Graph, lanes_width(lane_count), self.row_width());
        SettingsStore::update_preferences(cx, |preferences| {
            preferences.graph_column_width = Some(width.as_f32().round() as u32);
        });
    }
}

#[derive(Clone, Copy)]
struct SearchResults {
    waiting: bool,
    active: bool,
    current: Option<usize>,
    count: usize,
}

impl SearchResults {
    fn position(self) -> String {
        match (self.current, self.count) {
            _ if self.waiting => "...".to_string(),
            _ if !self.active => String::new(),
            (_, 0) => "No results".to_string(),
            (Some(current), count) => format!("{} of {count}", current + 1),
            (None, count) => count.to_string(),
        }
    }

    fn has_matches(self) -> bool {
        self.count > 0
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Column {
    Labels,
    Graph,
}

impl Column {
    fn separator_id(self) -> &'static str {
        match self {
            Column::Labels => "labels-separator",
            Column::Graph => "graph-separator",
        }
    }

    fn limits(self) -> (Pixels, Pixels) {
        match self {
            Column::Labels => (px(LABELS_MIN_WIDTH), px(LABELS_MAX_WIDTH)),
            Column::Graph => (graph_min_width(), px(GRAPH_MAX_WIDTH)),
        }
    }
}

#[derive(Clone)]
struct ColumnDrag(EntityId);

impl Render for ColumnDrag {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[derive(Clone)]
struct LaneScrollDrag(EntityId);

impl Render for LaneScrollDrag {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

struct ThumbDrag {
    start_x: Pixels,
    left: Pixels,
}

struct ColumnResize {
    column: Column,
    start_x: Pixels,
    start_width: Pixels,
    width: Pixels,
    moved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ColumnWidths {
    labels: Pixels,
    graph: Pixels,
}

impl ColumnWidths {
    fn wanted(preferences: &Preferences, lane_count: usize) -> Self {
        let (labels_min, labels_max) = Column::Labels.limits();
        let (graph_min, graph_max) = Column::Graph.limits();
        Self {
            labels: px(saved_width(
                preferences.labels_column_width,
                LABELS_WIDTH,
                labels_min.as_f32(),
                labels_max.as_f32(),
            )),
            graph: px(saved_width(
                preferences.graph_column_width,
                default_graph_width(lane_count).as_f32(),
                graph_min.as_f32(),
                graph_max.as_f32(),
            )),
        }
    }

    fn with(self, column: Column, width: Pixels) -> Self {
        match column {
            Column::Labels => Self {
                labels: width,
                ..self
            },
            Column::Graph => Self {
                graph: width,
                ..self
            },
        }
    }
}

fn graph_min_width() -> Pixels {
    GraphColumn::narrowest()
}

fn default_graph_width(lane_count: usize) -> Pixels {
    GraphColumn::width_showing(
        GRAPH_DEFAULT_MAX_LANES,
        lane_count.max(GRAPH_DEFAULT_MIN_LANES),
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct RowLayout {
    labels_width: Pixels,
    column: GraphColumn,
    shows_time: bool,
    row_width: Pixels,
}

impl RowLayout {
    fn fit(wanted: ColumnWidths, lane_count: usize, first_lane: usize, row_width: Pixels) -> Self {
        let room = row_width - px(MESSAGE_MIN_WIDTH);
        let labels_width = wanted
            .labels
            .min(room - wanted.graph)
            .max(px(LABELS_MIN_WIDTH));
        let graph_width = wanted.graph.min(room - labels_width).max(graph_min_width());
        let message_width = row_width - labels_width - graph_width;
        Self {
            labels_width,
            column: GraphColumn::new(graph_width, lane_count, first_lane),
            shows_time: message_width >= px(MESSAGE_SPACING + SUMMARY_MIN_WIDTH + TIME_WIDTH),
            row_width,
        }
    }

    fn width_of(&self, column: Column) -> Pixels {
        match column {
            Column::Labels => self.labels_width,
            Column::Graph => self.column.width,
        }
    }

    fn resized(&self, column: Column, wanted: Pixels, row_width: Pixels) -> Pixels {
        let (min, max) = column.limits();
        let other = match column {
            Column::Labels => self.column.width,
            Column::Graph => self.labels_width,
        };
        let room = row_width - px(MESSAGE_MIN_WIDTH) - other;
        wanted.min(room).min(max).max(min)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WorkingLine {
    lane: usize,
    head: Option<usize>,
}

impl WorkingLine {
    fn of(snapshot: &Snapshot) -> Option<Self> {
        if !matches!(snapshot.rows.first(), Some(HistoryRow::WorkingTree)) {
            return None;
        }
        let lane = snapshot.graph.first()?.outgoing().next()?;
        let head = snapshot
            .head_id
            .as_deref()
            .and_then(|head| snapshot.rows.iter().position(|row| row.id() == Some(head)));
        Some(Self { lane, head })
    }

    fn segment(&self, index: usize) -> Option<(usize, Segment)> {
        let segment = match self.head {
            _ if index == 0 => Segment::Outgoing,
            Some(head) if index == head => Segment::Incoming,
            Some(head) if index > head => return None,
            _ => Segment::Passing,
        };
        Some((self.lane, segment))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

struct PreparedRows {
    snapshot: Weak<Snapshot>,
    forge: Option<Forge>,
    working_line: Option<WorkingLine>,
    changes: Option<ChangeCounts>,
    dates: RowDates,
}

impl PreparedRows {
    fn new(snapshot: &Arc<Snapshot>, current_time: i64) -> Self {
        Self {
            snapshot: Arc::downgrade(snapshot),
            forge: Forge::of_remotes(&snapshot.remotes),
            working_line: WorkingLine::of(snapshot),
            changes: snapshot
                .has_working_tree_row()
                .then(|| ChangeCounts::of(&snapshot.status)),
            dates: RowDates::new(&snapshot.rows, current_time),
        }
    }

    fn were_prepared_for(&self, snapshot: &Arc<Snapshot>) -> bool {
        self.snapshot.as_ptr() == Arc::as_ptr(snapshot)
    }
}

struct RowDates {
    periods: Vec<(usize, SharedString)>,
    reference_time: i64,
    changes_at: i64,
}

impl RowDates {
    fn new(rows: &[HistoryRow], reference_time: i64) -> Self {
        let mut periods: Vec<(usize, SharedString)> = Vec::new();
        let mut changes_at = i64::MAX;
        for (index, row) in rows.iter().enumerate() {
            let period = match row.commit() {
                Some(commit) => {
                    changes_at = changes_at
                        .min(relative_time_changes_at(reference_time, commit.commit_time));
                    relative_time(reference_time, commit.commit_time)
                }
                None => String::new(),
            };
            if periods.last().is_none_or(|(_, last)| *last != period) {
                periods.push((index, period.into()));
            }
        }
        Self {
            periods,
            reference_time,
            changes_at,
        }
    }

    fn read_the_same_at(&self, time: i64) -> bool {
        (self.reference_time..self.changes_at).contains(&time)
    }

    fn period_starting_at(&self, index: usize) -> Option<SharedString> {
        let found = self
            .periods
            .binary_search_by_key(&index, |(first, _)| *first)
            .ok()?;
        let (_, period) = &self.periods[found];
        (!period.is_empty()).then(|| period.clone())
    }
}

#[derive(Clone)]
struct RowLabel {
    snapshot: Arc<Snapshot>,
    index: usize,
    position: usize,
}

impl RowLabel {
    fn new(snapshot: &Arc<Snapshot>, index: usize, position: usize) -> Self {
        Self {
            snapshot: snapshot.clone(),
            index,
            position,
        }
    }

    fn label(&self) -> Option<&RefLabel> {
        labels_of(self.snapshot.rows.get(self.index)?).get(self.position)
    }
}

struct RowContent<'a> {
    snapshot: &'a Arc<Snapshot>,
    index: usize,
    row: &'a HistoryRow,
    selected: bool,
    dimmed: bool,
    list_room: Option<Pixels>,
    dotted: Option<(usize, Segment)>,
    avatar: Option<Arc<RenderImage>>,
    changes: Option<ChangeCounts>,
    period: Option<SharedString>,
}

fn labels_of(row: &HistoryRow) -> &[RefLabel] {
    match row {
        HistoryRow::Commit { labels, .. } => labels,
        HistoryRow::WorkingTree | HistoryRow::Stash { .. } => &[],
    }
}

fn summary_of(row: &HistoryRow) -> SharedString {
    match row {
        HistoryRow::WorkingTree => SharedString::new_static(WORKING_TREE_TITLE),
        HistoryRow::Commit { commit, .. } => SharedString::from(&*commit.summary),
        HistoryRow::Stash { stash, .. } => stash.message.as_str().into(),
    }
}

fn node_kind<'a>(row: &'a HistoryRow, avatar: Option<&'a Arc<RenderImage>>) -> NodeKind<'a> {
    match row {
        HistoryRow::WorkingTree => NodeKind::WorkingTree,
        HistoryRow::Commit { commit, .. } if commit.is_merge() => NodeKind::Merge,
        HistoryRow::Commit { commit, .. } => NodeKind::Author(&commit.author_email, avatar),
        HistoryRow::Stash { .. } => NodeKind::Stash,
    }
}

fn render_label(
    shown: RowLabel,
    label: &RefLabel,
    lane_color: Hsla,
    palette: &Palette,
    store: &Entity<RepositoryStore>,
) -> impl IntoElement + use<> {
    let id = ("label", shown.index);
    let menu_label = shown.clone();
    let chip = label_chip(id, shown, label, lane_color, palette, store, false);
    if label.kind == RefLabelKind::DetachedHead {
        return chip.into_any_element();
    }
    let menu_store = store.clone();
    chip.context_menu(move |menu, window, cx| match menu_label.label() {
        Some(label) => label_menu(menu, &menu_store, label, window, cx),
        None => menu,
    })
    .into_any_element()
}

fn label_chip(
    id: impl Into<ElementId>,
    shown: RowLabel,
    label: &RefLabel,
    lane_color: Hsla,
    palette: &Palette,
    store: &Entity<RepositoryStore>,
    wide: bool,
) -> Stateful<Div> {
    let amount = if label.is_current { 0.5 } else { 0.25 };
    let text_color = if label.is_current {
        palette.text_strong
    } else {
        palette.text
    };
    let activated_store = store.clone();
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
        .child(
            div()
                .when(wide, |name| name.flex_1())
                .truncate()
                .child(SharedString::from(label.name.as_str())),
        )
        .children(
            trailing_icons(label)
                .into_iter()
                .map(|icon| render_chip_icon(icon, &shown)),
        )
        .on_click(move |event: &ClickEvent, _, cx| {
            if event.click_count() > 1
                && let Some(label) = shown.label()
            {
                activate_label(&activated_store, label, cx);
            }
        })
}

fn render_chip_icon(icon: IconName, shown: &RowLabel) -> AnyElement {
    if icon != IconName::Cloud {
        return Icon::new(icon).xsmall().into_any_element();
    }
    let hovered = shown.clone();
    div()
        .id("remotes")
        .child(Icon::new(icon).xsmall())
        .tooltip(move |window, cx| {
            let remotes = hovered.label().map_or(&[][..], |label| &label.remotes);
            Tooltip::new(remotes_tooltip(remotes)).build(window, cx)
        })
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

fn author_tooltip(commit: &Commit) -> String {
    let author = format!("{} <{}>", commit.author_name, commit.author_email);
    if commit.committer_name == commit.author_name && commit.committer_email == commit.author_email
    {
        author
    } else {
        format!(
            "{author}\nCommitted by {} <{}>",
            commit.committer_name, commit.committer_email
        )
    }
}

fn date_top() -> f32 {
    (1. - DATE_HEIGHT) / 2.
}

fn render_date(period: SharedString, palette: &Palette) -> impl IntoElement + use<> {
    h_flex()
        .absolute()
        .top(px(date_top()))
        .right(px(DATE_RIGHT))
        .h(px(DATE_HEIGHT))
        .px_1p5()
        .rounded_sm()
        .bg(palette.panel_header)
        .text_xs()
        .text_color(palette.text_muted)
        .child(period)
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
                .find(|commit| snapshot.head_id.as_deref() == Some(&*commit.id))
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
                .text_color(palette.text)
                .child(Icon::new(icon).xsmall().text_color(color))
                .child(count.to_string())
        })
    };
    h_flex()
        .ml_2()
        .gap_3()
        .flex_shrink_0()
        .children(count(IconName::Pencil, changes.modified, palette.modified))
        .children(count(IconName::Plus, changes.added, palette.added))
        .children(count(IconName::Minus, changes.deleted, palette.danger))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;

    use gpui_kit::{AnyWindowHandle, TestAppContext, WindowOptions};

    use super::*;
    use crate::git::Commit;
    use crate::git::test_support::TestRepository;
    use crate::graph::GraphRow;
    use crate::settings::Settings;
    use crate::{theme, ui};

    fn open_graph(
        test: &TestRepository,
        cx: &mut TestAppContext,
    ) -> (AnyWindowHandle, Entity<RepositoryStore>, Entity<GraphView>) {
        cx.update(|cx| {
            ui::init(cx);
            theme::init(cx);
            SettingsStore::keep_in_memory(Settings::default(), cx);
            let store = cx.new(|cx| RepositoryStore::new(test.repository.clone(), cx));
            let shown = store.clone();
            let (handle, graph) =
                gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                    cx.new(|cx| GraphView::new(shown, window, cx))
                })
                .unwrap();
            (handle, store, graph)
        })
    }

    fn count_redraws(
        graph: &Entity<GraphView>,
        cx: &mut TestAppContext,
    ) -> (Rc<Cell<usize>>, Subscription) {
        let redraws = Rc::new(Cell::new(0));
        let counting = cx.update(|cx| {
            let redraws = redraws.clone();
            cx.observe(graph, move |_, _| redraws.set(redraws.get() + 1))
        });
        (redraws, counting)
    }

    fn widths(labels: f32, graph: f32) -> ColumnWidths {
        ColumnWidths {
            labels: px(labels),
            graph: px(graph),
        }
    }

    fn commit_row(id: &str, parents: &[&str]) -> HistoryRow {
        HistoryRow::Commit {
            commit: Commit {
                id: id.into(),
                parents: parents.iter().map(|parent| (*parent).into()).collect(),
                author_name: "Ada".into(),
                author_email: "ada@example.com".into(),
                author_time: 0,
                committer_name: "Ada".into(),
                committer_email: "ada@example.com".into(),
                commit_time: 0,
                summary: id.into(),
                body: Box::default(),
            },
            labels: Box::default(),
        }
    }

    fn dated_row(id: &str, commit_time: i64) -> HistoryRow {
        let mut row = commit_row(id, &[]);
        if let HistoryRow::Commit { commit, .. } = &mut row {
            commit.commit_time = commit_time;
        }
        row
    }

    fn lane_row(lane: usize, passing: &[usize], outgoing: &[usize]) -> GraphRow {
        GraphRow::new(lane, passing, &[], outgoing)
    }

    #[test]
    fn a_wide_panel_keeps_the_wanted_column_widths() {
        let layout = RowLayout::fit(widths(200., 300.), 8, 0, px(1200.));

        assert_eq!(layout.labels_width, px(200.));
        assert_eq!(layout.column.width, px(300.));
        assert!(!layout.column.is_clipped());
    }

    #[test]
    fn a_narrow_panel_shrinks_the_labels_before_the_graph_and_the_messages() {
        let layout = RowLayout::fit(widths(200., 200.), 8, 0, px(420.));

        assert!(layout.labels_width < px(200.));
        assert_eq!(layout.column.width, px(200.));
        assert!(layout.labels_width + layout.column.width + px(MESSAGE_MIN_WIDTH) <= px(420.));
    }

    #[test]
    fn a_graph_column_narrower_than_its_lanes_cuts_them_instead_of_squeezing_them() {
        let narrow = RowLayout::fit(widths(200., 120.), 30, 0, px(1200.));
        let wide = RowLayout::fit(widths(200., lanes_width(30).as_f32()), 30, 0, px(1600.));

        assert_eq!(narrow.column.width, px(120.));
        assert!(narrow.column.is_clipped());
        assert!(!wide.column.is_clipped());
    }

    #[test]
    fn the_avatar_names_the_author_and_a_different_committer() {
        let mut commit = Commit {
            author_name: "Ada Lovelace".into(),
            author_email: "ada@example.com".into(),
            committer_name: "Ada Lovelace".into(),
            committer_email: "ada@example.com".into(),
            id: "a".repeat(40).into(),
            parents: Box::default(),
            author_time: 0,
            commit_time: 0,
            summary: Box::default(),
            body: Box::default(),
        };
        assert_eq!(author_tooltip(&commit), "Ada Lovelace <ada@example.com>");

        commit.committer_name = "Bob".into();
        commit.committer_email = "bob@example.com".into();
        assert_eq!(
            author_tooltip(&commit),
            "Ada Lovelace <ada@example.com>\nCommitted by Bob <bob@example.com>"
        );
    }

    #[test]
    fn date_labels_of_neighbouring_rows_keep_apart_and_the_first_one_stays_whole() {
        let top = |index: usize| LIST_TOP_INSET + index as f32 * ROW_HEIGHT + date_top();

        assert!(top(0) >= 0.);
        for index in 0..3 {
            assert!(top(index) + DATE_HEIGHT + 8. <= top(index + 1));
        }
    }

    #[test]
    fn dates_show_only_where_they_fit_whole_next_to_the_shortest_message() {
        assert!(!RowLayout::fit(widths(200., 200.), 8, 0, px(560.)).shows_time);
        assert!(RowLayout::fit(widths(200., 200.), 8, 0, px(1200.)).shows_time);
    }

    #[test]
    fn messages_keep_their_room_in_any_panel_wide_enough_for_the_narrowest_columns() {
        for labels in [LABELS_MIN_WIDTH, 120., LABELS_WIDTH, LABELS_MAX_WIDTH] {
            for graph in [graph_min_width().as_f32(), 276., 900.] {
                for row_width in (300..1600).step_by(10) {
                    let row_width = px(row_width as f32);
                    let layout = RowLayout::fit(widths(labels, graph), 12, 0, row_width);
                    let message_width = row_width - layout.labels_width - layout.column.width;

                    assert!(layout.labels_width >= px(LABELS_MIN_WIDTH));
                    assert!(layout.column.width >= graph_min_width());
                    assert!(message_width >= px(MESSAGE_MIN_WIDTH));
                    assert!(
                        !layout.shows_time
                            || message_width
                                >= px(MESSAGE_SPACING + SUMMARY_MIN_WIDTH + TIME_WIDTH)
                    );
                }
            }
        }
    }

    #[test]
    fn until_resized_the_graph_column_fits_the_lanes_up_to_a_cap() {
        let preferences = Preferences::default();
        let wanted = |lane_count| ColumnWidths::wanted(&preferences, lane_count);

        assert_eq!(wanted(1).graph, lanes_width(GRAPH_DEFAULT_MIN_LANES));
        assert_eq!(wanted(7).graph, lanes_width(7));
        assert_eq!(
            wanted(40).graph,
            GraphColumn::width_showing(GRAPH_DEFAULT_MAX_LANES, 40)
        );
        assert!(wanted(40).graph > lanes_width(GRAPH_DEFAULT_MAX_LANES));
        assert_eq!(wanted(7).labels, px(LABELS_WIDTH));
    }

    #[test]
    fn saved_column_widths_come_back_within_their_limits() {
        let mut preferences = Preferences {
            labels_column_width: Some(150),
            graph_column_width: Some(640),
            ..Preferences::default()
        };
        assert_eq!(ColumnWidths::wanted(&preferences, 3), widths(150., 640.));

        preferences.labels_column_width = Some(5);
        preferences.graph_column_width = Some(90_000);
        assert_eq!(
            ColumnWidths::wanted(&preferences, 3),
            widths(LABELS_MIN_WIDTH, GRAPH_MAX_WIDTH)
        );
    }

    #[test]
    fn a_dragged_column_stays_within_its_limits_and_leaves_the_messages_their_room() {
        let row_width = px(1000.);
        let layout = RowLayout::fit(widths(200., 276.), 30, 0, row_width);

        assert_eq!(layout.resized(Column::Graph, px(400.), row_width), px(400.));
        assert_eq!(
            layout.resized(Column::Graph, px(5000.), row_width),
            row_width - px(MESSAGE_MIN_WIDTH) - px(200.)
        );
        assert_eq!(
            layout.resized(Column::Graph, px(-40.), row_width),
            graph_min_width()
        );
        assert_eq!(
            layout.resized(Column::Labels, px(10.), row_width),
            px(LABELS_MIN_WIDTH)
        );
        assert_eq!(
            layout.resized(Column::Labels, px(900.), row_width),
            row_width - px(MESSAGE_MIN_WIDTH) - px(276.)
        );
    }

    #[test]
    fn a_dragged_width_replaces_only_its_own_column() {
        let wanted = widths(200., 276.);

        assert_eq!(wanted.with(Column::Graph, px(500.)), widths(200., 500.));
        assert_eq!(wanted.with(Column::Labels, px(90.)), widths(90., 276.));
    }

    #[test]
    fn a_date_label_starts_wherever_the_relative_date_differs_from_the_row_above() {
        let now = 1_000_000_000;
        let minutes = |count: i64| now - count * 60;
        let rows = vec![
            HistoryRow::WorkingTree,
            dated_row("a", minutes(0)),
            dated_row("b", minutes(0)),
            dated_row("c", minutes(3)),
            dated_row("d", minutes(3)),
            dated_row("e", minutes(90)),
            dated_row("f", minutes(3)),
            dated_row("g", minutes(60 * 24 * 400)),
            dated_row("h", minutes(60 * 24 * 400)),
        ];
        let dates = RowDates::new(&rows, now);
        let period = |index: usize| -> Option<String> {
            let commit = rows.get(index)?.commit()?;
            Some(relative_time(now, commit.commit_time))
        };

        for index in 0..rows.len() {
            let previous = index.checked_sub(1).and_then(period);
            let expected = period(index).filter(|period| Some(period) != previous.as_ref());
            assert_eq!(
                dates.period_starting_at(index).map(String::from),
                expected,
                "row {index}"
            );
        }
        assert_eq!(dates.period_starting_at(1).as_deref(), Some("just now"));
        assert_eq!(dates.period_starting_at(rows.len()), None);
    }

    #[test]
    fn prepared_dates_hold_until_one_of_them_reads_differently() {
        let now = 1_000_000_000;
        let rows = vec![
            dated_row("a", now - 3 * 60 - 20),
            dated_row("b", now - 2 * 3600),
        ];
        let dates = RowDates::new(&rows, now);

        assert!(dates.read_the_same_at(now));
        assert!(dates.read_the_same_at(now + 39));
        assert!(!dates.read_the_same_at(now + 40));
        assert!(!dates.read_the_same_at(now - 1));
        assert_eq!(
            dates.period_starting_at(0).as_deref(),
            Some("3 minutes ago")
        );
        assert_eq!(
            RowDates::new(&rows, now + 40)
                .period_starting_at(0)
                .as_deref(),
            Some("4 minutes ago")
        );
        assert!(RowDates::new(&[HistoryRow::WorkingTree], now).read_the_same_at(i64::MAX - 1));
    }

    #[test]
    fn the_working_tree_line_is_dotted_down_to_the_head_commit_only() {
        let line = WorkingLine {
            lane: 0,
            head: Some(3),
        };

        assert_eq!(line.segment(0), Some((0, Segment::Outgoing)));
        assert_eq!(line.segment(1), Some((0, Segment::Passing)));
        assert_eq!(line.segment(2), Some((0, Segment::Passing)));
        assert_eq!(line.segment(3), Some((0, Segment::Incoming)));
        assert_eq!(line.segment(4), None);
    }

    #[test]
    fn the_working_tree_line_follows_its_lane_to_the_head_row() {
        let mut snapshot = Snapshot {
            rows: Arc::new(vec![
                HistoryRow::WorkingTree,
                commit_row("other", &["head"]),
                commit_row("head", &["root"]),
                commit_row("root", &[]),
            ]),
            graph: Arc::new(vec![
                lane_row(0, &[], &[0]),
                lane_row(1, &[0], &[0]),
                lane_row(0, &[], &[0]),
                lane_row(0, &[], &[]),
            ]),
            head_id: Some("head".to_string()),
            ..Snapshot::default()
        };
        assert_eq!(
            WorkingLine::of(&snapshot),
            Some(WorkingLine {
                lane: 0,
                head: Some(2)
            })
        );

        Arc::make_mut(&mut snapshot.rows).remove(0);
        Arc::make_mut(&mut snapshot.graph).remove(0);
        assert_eq!(WorkingLine::of(&snapshot), None);
    }

    #[gpui_kit::test]
    fn the_working_tree_field_and_the_commit_summary_follow_each_other(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        let (handle, store, graph) = open_graph(&test, cx);
        let field = cx.read(|cx| graph.read(cx).summary_input.clone());

        cx.update_window(handle, |_, window, cx| {
            field.update(cx, |field, cx| {
                field.set_value("Fix the parser", window, cx);
                cx.emit(InputEvent::Change);
            });
        })
        .unwrap();
        cx.run_until_parked();
        let summary = cx.read(|cx| store.read(cx).commit_summary().to_string());
        assert_eq!(summary, "Fix the parser");

        store.update(cx, |store, cx| {
            store.set_commit_summary("Reword the parser".to_string(), cx)
        });
        cx.run_until_parked();
        let shown = cx.read(|cx| field.read(cx).value().to_string());
        assert_eq!(shown, "Reword the parser");
    }

    #[gpui_kit::test]
    fn redraws_once_the_date_of_a_shown_commit_reads_differently(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        let (_, _, graph) = open_graph(&test, cx);
        cx.run_until_parked();
        let (redraws, _counting) = count_redraws(&graph, cx);
        let wait = |seconds: u64, cx: &mut TestAppContext| {
            cx.executor().advance_clock(Duration::from_secs(seconds));
            cx.run_until_parked();
        };

        wait(30, cx);
        assert_eq!(redraws.get(), 0);

        wait(35, cx);
        assert_eq!(redraws.get(), 1);
    }

    #[gpui_kit::test]
    fn prepares_the_rows_once_per_history_load(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.write("a.txt", "changed\n");
        test.write("b.txt", "new\n");
        let (_, store, graph) = open_graph(&test, cx);
        cx.run_until_parked();
        let prepared = |cx: &mut TestAppContext| {
            cx.read(|cx| {
                let rows = &graph.read(cx).rows;
                let shared = rows.were_prepared_for(store.read(cx).shared_snapshot());
                (shared, rows.dates.periods.as_ptr(), rows.changes)
            })
        };
        let (shared, periods, changes) = prepared(cx);
        assert!(shared);
        assert_eq!(
            changes,
            Some(ChangeCounts {
                modified: 1,
                added: 1,
                deleted: 0,
            })
        );

        graph.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(prepared(cx), (true, periods, changes));

        test.write("c.txt", "new\n");
        store.update(cx, |store, cx| store.refresh(cx));
        cx.run_until_parked();
        let (shared, _, changes) = prepared(cx);
        assert!(shared);
        assert_eq!(changes.map(|changes| changes.added), Some(2));
    }

    #[gpui_kit::test]
    fn redraws_when_a_key_keeps_the_selection_on_the_same_row(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        test.commit_file("b.txt", "b\n", "Second");
        let (_, store, graph) = open_graph(&test, cx);
        cx.run_until_parked();
        store.update(cx, |store, cx| store.select_row(0, cx));
        cx.run_until_parked();
        let (redraws, _counting) = count_redraws(&graph, cx);

        graph.update(cx, |graph, cx| graph.move_selection(-1, cx));
        cx.run_until_parked();

        assert_eq!(cx.read(|cx| store.read(cx).selected_index()), Some(0));
        assert_eq!(redraws.get(), 1);
    }

    #[gpui_kit::test]
    fn the_search_bar_keeps_its_query_and_results_while_it_leaves_and_opens_empty(
        cx: &mut TestAppContext,
    ) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        let (handle, _, graph) = open_graph(&test, cx);
        cx.run_until_parked();
        let draw = |cx: &mut TestAppContext| {
            cx.update_window(handle, |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
        };
        let query = |cx: &TestAppContext| {
            cx.read(|cx| graph.read(cx).search_input.read(cx).value().to_string())
        };
        let shown = |cx: &TestAppContext| {
            cx.read(|cx| {
                graph
                    .read(cx)
                    .search_bar
                    .shown()
                    .map(|results| (results.position(), results.has_matches()))
            })
        };
        let search_is_focused = |cx: &mut TestAppContext| {
            cx.update_window(handle, |_, window, cx| {
                graph
                    .read(cx)
                    .search_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
            })
            .unwrap()
        };
        let found = Some(("1 of 1".to_string(), true));

        cx.update_window(handle, |_, window, cx| {
            graph.update(cx, |graph, cx| {
                graph.open_search(window, cx);
                graph
                    .search_input
                    .update(cx, |input, cx| input.set_value("First", window, cx));
                graph.search_after_delay(cx);
            })
        })
        .unwrap();
        draw(cx);
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        draw(cx);
        assert_eq!(shown(cx), found);

        cx.update_window(handle, |_, window, cx| {
            graph.update(cx, |graph, cx| graph.close_search(window, cx))
        })
        .unwrap();
        draw(cx);
        cx.executor().advance_clock(Duration::from_millis(60));
        draw(cx);
        assert_eq!(shown(cx), found);
        assert_eq!(query(cx), "First");
        assert!(!search_is_focused(cx));

        cx.executor().advance_clock(Duration::from_millis(100));
        draw(cx);
        assert_eq!(shown(cx), None);

        cx.update_window(handle, |_, window, cx| {
            graph.update(cx, |graph, cx| graph.open_search(window, cx))
        })
        .unwrap();
        draw(cx);
        assert_eq!(shown(cx), Some((String::new(), false)));
        assert_eq!(query(cx), "");
        assert!(search_is_focused(cx));
    }

    #[gpui_kit::test]
    fn redraws_when_the_search_stops_waiting_for_an_unchanged_query(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        let (_, _, graph) = open_graph(&test, cx);
        cx.run_until_parked();
        let (redraws, _counting) = count_redraws(&graph, cx);

        graph.update(cx, |graph, cx| graph.search_after_delay(cx));
        cx.run_until_parked();
        assert_eq!(redraws.get(), 1);

        cx.executor().advance_clock(SEARCH_DELAY);
        cx.run_until_parked();
        assert!(!cx.read(|cx| graph.read(cx).search_waiting));
        assert_eq!(redraws.get(), 2);
    }
}
