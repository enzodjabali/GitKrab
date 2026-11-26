mod changes_panel;
mod details;
mod diff_panel;
mod file_list;
mod file_rows;
mod graph_canvas;
mod graph_view;
mod sidebar;
mod sidebar_rows;
mod store;

use std::time::Duration;

use gpui_kit::component::notification::Notification;
use gpui_kit::component::{StyledExt, WindowExt, h_flex, h_resizable, resizable_panel, v_flex};
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Window,
    div, px,
};

use crate::git::{Head, Repository, short_id};
use crate::theme::Palette;
use crate::ui::profile_menu::ProfileMenu;

use changes_panel::ChangesPanel;
use details::DetailsPanel;
use diff_panel::DiffPanel;
use graph_view::GraphView;
use sidebar::Sidebar;
use store::{RepositoryStore, Selection, StoreEvent};

pub const TOOLBAR_HEIGHT: f32 = 50.;
const POLL_INTERVAL: Duration = Duration::from_secs(4);
const SIDEBAR_WIDTH: f32 = 250.;
const SIDEBAR_MIN_WIDTH: f32 = 170.;
const SIDEBAR_MAX_WIDTH: f32 = 520.;
const DETAILS_WIDTH: f32 = 380.;
const DETAILS_MIN_WIDTH: f32 = 280.;
const DETAILS_MAX_WIDTH: f32 = 720.;

pub struct RepositoryView {
    store: Entity<RepositoryStore>,
    graph: Entity<GraphView>,
    sidebar: Entity<Sidebar>,
    details: Entity<DetailsPanel>,
    changes: Entity<ChangesPanel>,
    diff: Entity<DiffPanel>,
    _subscriptions: Vec<Subscription>,
}

impl RepositoryView {
    pub fn new(repository: Repository, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = cx.new(|cx| RepositoryStore::new(repository, cx));
        let graph = cx.new(|cx| GraphView::new(store.clone(), cx));
        let sidebar = cx.new(|cx| Sidebar::new(store.clone(), window, cx));
        let details = cx.new(|cx| DetailsPanel::new(store.clone(), cx));
        let changes = cx.new(|cx| ChangesPanel::new(store.clone(), window, cx));
        let diff = cx.new(|cx| DiffPanel::new(store.clone(), cx));
        Self::poll_for_changes(&store, window, cx);
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe_in(&store, window, Self::on_store_event),
            cx.observe_window_activation(window, |view, window, cx| {
                if window.is_window_active() {
                    view.store.update(cx, |store, cx| store.refresh(cx));
                }
            }),
        ];
        Self {
            store,
            graph,
            sidebar,
            details,
            changes,
            diff,
            _subscriptions: subscriptions,
        }
    }

    fn poll_for_changes(
        store: &Entity<RepositoryStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let store = store.downgrade();
        cx.spawn_in(window, async move |_, cx| {
            loop {
                cx.background_executor().timer(POLL_INTERVAL).await;
                let window_is_active = cx.update(|window, _| window.is_window_active());
                let Ok(window_is_active) = window_is_active else {
                    break;
                };
                if !window_is_active {
                    continue;
                }
                let refreshed = store.update(cx, |store, cx| store.refresh_when_idle(cx));
                if refreshed.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn on_store_event(
        &mut self,
        _store: &Entity<RepositoryStore>,
        event: &StoreEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            StoreEvent::Failed(message) => {
                window.push_notification(Notification::error(message.clone()), cx);
            }
            StoreEvent::Revealed | StoreEvent::Committed => {}
        }
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let store = self.store.read(cx);
        let branch = match &store.snapshot().head {
            Some(Head::Branch(name)) | Some(Head::Unborn(name)) => name.clone(),
            Some(Head::Detached(id)) => short_id(id).to_string(),
            None => String::new(),
        };
        let caption = |label: &'static str, value: String| {
            v_flex()
                .child(div().text_xs().text_color(palette.text_muted).child(label))
                .child(
                    div()
                        .font_semibold()
                        .text_color(palette.text_strong)
                        .child(value),
                )
        };
        h_flex()
            .h(px(TOOLBAR_HEIGHT))
            .flex_shrink_0()
            .px_3()
            .justify_between()
            .bg(palette.toolbar)
            .border_b_1()
            .border_color(palette.separator)
            .child(
                h_flex()
                    .gap_6()
                    .child(caption("repository", store.repository().name()))
                    .child(caption("branch", branch)),
            )
            .child(ProfileMenu)
    }
}

impl Render for RepositoryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let center = if store.opened_diff().is_some() {
            self.diff.clone().into_any_element()
        } else {
            self.graph.clone().into_any_element()
        };
        let side = if *store.selection() == Selection::WorkingTree {
            self.changes.clone().into_any_element()
        } else {
            self.details.clone().into_any_element()
        };
        let panels = h_resizable("repository-panels")
            .child(
                resizable_panel()
                    .size(px(SIDEBAR_WIDTH))
                    .size_range(px(SIDEBAR_MIN_WIDTH)..px(SIDEBAR_MAX_WIDTH))
                    .child(self.sidebar.clone()),
            )
            .child(resizable_panel().child(center))
            .child(
                resizable_panel()
                    .size(px(DETAILS_WIDTH))
                    .size_range(px(DETAILS_MIN_WIDTH)..px(DETAILS_MAX_WIDTH))
                    .child(side),
            );
        v_flex()
            .size_full()
            .child(self.render_toolbar(cx))
            .child(div().flex_1().overflow_hidden().child(panels))
    }
}
