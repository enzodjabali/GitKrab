mod blame_view;
mod changes_panel;
mod commands;
mod details;
mod dialogs;
mod diff_panel;
mod file_history;
mod file_list;
mod file_rows;
mod graph_canvas;
mod graph_view;
mod menus;
mod pending_banner;
mod rebase_dialog;
mod reference_drop;
mod sidebar;
mod sidebar_rows;
mod store;
mod toolbar;

use std::time::{Duration, Instant};

use gpui_kit::component::notification::Notification;
use gpui_kit::component::{WindowExt, h_resizable, resizable_panel, v_flex};
use gpui_kit::{
    AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Render, Styled,
    Subscription, Window, div, px,
};

use crate::git::Repository;
use crate::settings::SettingsStore;

use changes_panel::ChangesPanel;
pub use commands::RepositoryCommand;
use details::DetailsPanel;
use dialogs::{open_force_push_dialog, open_upstream_dialog};
use diff_panel::DiffPanel;
use graph_view::GraphView;
use pending_banner::render_pending_banner;
use sidebar::Sidebar;
use store::{RepositoryStore, Selection, StoreEvent};
pub use toolbar::TOOLBAR_HEIGHT;
use toolbar::render_toolbar;

const POLL_INTERVAL: Duration = Duration::from_secs(4);
const SECONDS_PER_MINUTE: u64 = 60;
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
        let graph = cx.new(|cx| GraphView::new(store.clone(), window, cx));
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

    pub fn run(&mut self, command: RepositoryCommand, window: &mut Window, cx: &mut Context<Self>) {
        command.run(&self.store, window, cx);
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.store
            .update(cx, |store, cx| store.refresh_when_idle(cx));
    }

    pub fn open_folder(&mut self, cx: &mut Context<Self>) {
        cx.open_with_system(self.store.read(cx).repository().root());
    }

    pub fn search_commits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.close_diff(cx));
        self.graph
            .update(cx, |graph, cx| graph.open_search(window, cx));
    }

    fn poll_for_changes(
        store: &Entity<RepositoryStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let location = store.read(cx).repository().location().to_path_buf();
        let store = store.downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let mut last_fetch = Instant::now();
            loop {
                cx.background_executor().timer(POLL_INTERVAL).await;
                let Ok((is_visible, fetch_interval)) = cx.update(|window, cx| {
                    let minutes = SettingsStore::preferences(cx).auto_fetch_minutes;
                    let interval = Duration::from_secs(u64::from(minutes) * SECONDS_PER_MINUTE);
                    let shown = SettingsStore::active_profile(cx)
                        .and_then(|profile| profile.active_repository.as_deref());
                    let is_visible = window.is_window_active() && shown == Some(location.as_path());
                    (is_visible, interval)
                }) else {
                    break;
                };
                let fetch_is_due =
                    !fetch_interval.is_zero() && last_fetch.elapsed() >= fetch_interval;
                if fetch_is_due {
                    last_fetch = Instant::now();
                }
                let updated = store.update(cx, |store, cx| {
                    if fetch_is_due {
                        store.fetch_in_background(cx);
                    } else if is_visible {
                        store.refresh_when_idle(cx);
                    }
                });
                if updated.is_err() {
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
            StoreEvent::Succeeded(message) => {
                window.push_notification(Notification::success(message.clone()), cx);
            }
            StoreEvent::UpstreamNeeded(branch) => {
                open_upstream_dialog(self.store.clone(), branch.clone(), window, cx);
            }
            StoreEvent::PushRejected {
                target,
                set_upstream,
            } => {
                open_force_push_dialog(
                    self.store.clone(),
                    target.clone(),
                    *set_upstream,
                    window,
                    cx,
                );
            }
            StoreEvent::DiffOpened => {
                let focus = self.diff.focus_handle(cx);
                window.focus(&focus, cx);
            }
            StoreEvent::Revealed | StoreEvent::Committed => {}
        }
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
        let preferences = SettingsStore::preferences(cx);
        let panels = h_resizable("repository-panels")
            .child(
                resizable_panel()
                    .visible(preferences.show_sidebar)
                    .size(px(SIDEBAR_WIDTH))
                    .size_range(px(SIDEBAR_MIN_WIDTH)..px(SIDEBAR_MAX_WIDTH))
                    .child(self.sidebar.clone()),
            )
            .child(resizable_panel().child(center))
            .child(
                resizable_panel()
                    .visible(preferences.show_details)
                    .size(px(DETAILS_WIDTH))
                    .size_range(px(DETAILS_MIN_WIDTH)..px(DETAILS_MAX_WIDTH))
                    .child(side),
            );
        v_flex()
            .size_full()
            .child(render_toolbar(&self.store, cx))
            .children(render_pending_banner(&self.store, cx))
            .child(div().flex_1().overflow_hidden().child(panels))
    }
}
