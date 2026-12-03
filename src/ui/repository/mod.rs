mod blame_view;
mod changes_panel;
mod commands;
mod date_refresh;
mod details;
mod dialogs;
mod diff_panel;
mod file_history;
mod file_list;
mod file_manager;
mod file_preview;
mod file_rows;
mod graph_canvas;
mod graph_view;
mod label_list;
mod menu_entries;
mod menus;
mod pdf_view;
mod pending_banner;
mod push_banner;
mod rebase_dialog;
mod reference_drop;
mod sidebar;
mod sidebar_fold;
mod sidebar_rows;
mod store;
mod toolbar;

use std::path::Path;
use std::time::Duration;

use gpui_kit::component::notification::Notification;
use gpui_kit::component::{WindowExt, h_resizable, resizable_panel, v_flex};
use gpui_kit::{
    App, AppContext, AsyncApp, Context, Entity, Focusable, IntoElement, ParentElement, Pixels,
    Render, StyleRefinement, Styled, Subscription, Task, WeakEntity, Window, div, px,
};

use crate::git::Repository;
use crate::memory;
use crate::settings::{Preferences, SettingsStore};
use crate::watcher::RepositoryWatcher;

use changes_panel::ChangesPanel;
pub use commands::RepositoryCommand;
use details::DetailsPanel;
use dialogs::open_upstream_dialog;
use diff_panel::DiffPanel;
use graph_view::GraphView;
use pending_banner::render_pending_banner;
use push_banner::render_push_banner;
use sidebar::Sidebar;
pub use store::forget_opened_files;
use store::{RepositoryStore, Selection, StoreEvent};
pub use toolbar::TOOLBAR_HEIGHT;
use toolbar::Toolbar;

const POLL_INTERVAL: Duration = Duration::from_secs(4);
const RETURN_FETCH_AGE: Duration = Duration::from_secs(30);
const SETTLE_DELAY: Duration = Duration::from_millis(120);
const REFRESH_SPACING: Duration = Duration::from_millis(500);
const LOADING_RECHECK: Duration = Duration::from_millis(100);
const SECONDS_PER_MINUTE: u64 = 60;
const SIDEBAR_WIDTH: f32 = 250.;
const SIDEBAR_MIN_WIDTH: f32 = 170.;
const SIDEBAR_MAX_WIDTH: f32 = 520.;
const DETAILS_WIDTH: f32 = 380.;
const DETAILS_MIN_WIDTH: f32 = 280.;
const DETAILS_MAX_WIDTH: f32 = 720.;

pub struct RepositoryView {
    store: Entity<RepositoryStore>,
    toolbar: Entity<Toolbar>,
    graph: Entity<GraphView>,
    sidebar: Entity<Sidebar>,
    details: Entity<DetailsPanel>,
    changes: Entity<ChangesPanel>,
    diff: Entity<DiffPanel>,
    watching: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl RepositoryView {
    pub fn new(repository: Repository, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = cx.new(|cx| RepositoryStore::new(repository, cx));
        let toolbar = cx.new(|cx| Toolbar::new(store.clone(), cx));
        let graph = cx.new(|cx| GraphView::new(store.clone(), window, cx));
        let sidebar = cx.new(|cx| Sidebar::new(store.clone(), window, cx));
        let details = cx.new(|cx| DetailsPanel::new(store.clone(), cx));
        let changes = cx.new(|cx| ChangesPanel::new(store.clone(), window, cx));
        let diff = cx.new(|cx| DiffPanel::new(store.clone(), cx));
        Self::poll_for_changes(&store, window, cx);
        let watching = Self::watch_for_changes(&store, cx);
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe_in(&store, window, Self::on_store_event),
            cx.observe_window_activation(window, |view, window, cx| {
                if window.is_window_active() && view.is_shown(cx) {
                    view.store.update(cx, |store, cx| store.refresh(cx));
                    view.fetch_unless_fetched_recently(cx);
                }
            }),
            cx.on_release(|_, cx| memory::return_freed_memory(cx)),
        ];
        Self {
            store,
            toolbar,
            graph,
            sidebar,
            details,
            changes,
            diff,
            watching: Some(watching),
            _subscriptions: subscriptions,
        }
    }

    pub fn run(&mut self, command: RepositoryCommand, window: &mut Window, cx: &mut Context<Self>) {
        command.run(&self.store, window, cx);
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.watching.is_none() {
            self.watching = Some(Self::watch_for_changes(&self.store, cx));
        }
        self.store
            .update(cx, |store, cx| store.refresh_when_idle(cx));
        self.fetch_unless_fetched_recently(cx);
    }

    fn is_shown(&self, cx: &App) -> bool {
        is_shown(self.store.read(cx).repository().location(), cx)
    }

    fn fetch_unless_fetched_recently(&self, cx: &mut Context<Self>) {
        let auto_fetch = SettingsStore::preferences(cx).auto_fetch_minutes > 0;
        if auto_fetch && self.is_shown(cx) {
            self.store.update(cx, |store, cx| {
                store.fetch_unless_fetched_within(RETURN_FETCH_AGE, cx);
            });
        }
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
        cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor().timer(POLL_INTERVAL).await;
                let Ok((shown, is_visible, fetch_interval)) = cx.update(|window, cx| {
                    let minutes = SettingsStore::preferences(cx).auto_fetch_minutes;
                    let interval = Duration::from_secs(u64::from(minutes) * SECONDS_PER_MINUTE);
                    let shown = is_shown(&location, cx);
                    (shown, window.is_window_active() && shown, interval)
                }) else {
                    break;
                };
                if !shown && view.update(cx, |view, _| view.watching = None).is_err() {
                    break;
                }
                let updated = store.update(cx, |store, cx| {
                    let fetched = !fetch_interval.is_zero()
                        && store.fetch_unless_fetched_within(fetch_interval, cx);
                    if !fetched && is_visible {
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

    fn watch_for_changes(store: &Entity<RepositoryStore>, cx: &mut Context<Self>) -> Task<()> {
        let repository = store.read(cx).repository().clone();
        let store = store.downgrade();
        cx.spawn(async move |_, cx| {
            let location = repository.location().to_path_buf();
            let (sender, changes) = async_channel::bounded(1);
            let started = cx
                .background_spawn(async move { RepositoryWatcher::start(repository, sender) })
                .await;
            let Some(mut watcher) = started else {
                return;
            };
            while changes.recv().await.is_ok() {
                cx.background_executor().timer(SETTLE_DELAY).await;
                while changes.try_recv().is_ok() {}
                if watcher.has_new_directories() {
                    watcher = cx
                        .background_spawn(async move {
                            watcher.follow_new_directories();
                            watcher
                        })
                        .await;
                }
                if refresh_when_shown(&store, &location, cx).await.is_none() {
                    break;
                }
                cx.background_executor().timer(REFRESH_SPACING).await;
            }
        })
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
            StoreEvent::Informed(message) => {
                window.push_notification(Notification::info(message.clone()), cx);
            }
            StoreEvent::Warned(message) => {
                window.push_notification(Notification::warning(message.clone()), cx);
            }
            StoreEvent::UpstreamNeeded(branch) => {
                open_upstream_dialog(self.store.clone(), branch.clone(), window, cx);
            }
            StoreEvent::MessageEditRequested(commit) => {
                SettingsStore::update_preferences(cx, |preferences| {
                    preferences.show_details = true;
                });
                self.details
                    .update(cx, |details, cx| details.edit_message(commit, window, cx));
            }
            StoreEvent::DiffOpened => {
                let focus = self.diff.focus_handle(cx);
                window.focus(&focus, cx);
            }
            StoreEvent::Revealed
            | StoreEvent::Committed
            | StoreEvent::CommitRequested
            | StoreEvent::SummaryChanged => {}
        }
    }
}

fn is_shown(location: &Path, cx: &App) -> bool {
    SettingsStore::active_profile(cx).and_then(|profile| profile.active_repository.as_deref())
        == Some(location)
}

async fn refresh_when_shown(
    store: &WeakEntity<RepositoryStore>,
    location: &Path,
    cx: &mut AsyncApp,
) -> Option<()> {
    loop {
        let must_wait = store
            .update(cx, |store, cx| {
                let shown = is_shown(location, cx);
                let loading = store.is_loading();
                if shown {
                    store.refresh_when_idle(cx);
                }
                shown && loading
            })
            .ok()?;
        if !must_wait {
            return Some(());
        }
        cx.background_executor().timer(LOADING_RECHECK).await;
    }
}

impl Render for RepositoryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let filling = || StyleRefinement::default().size_full();
        let center = if store.opened_diff().is_some() {
            self.diff.clone().cached(filling()).into_any_element()
        } else {
            self.graph.clone().cached(filling()).into_any_element()
        };
        let side = if *store.selection() == Selection::WorkingTree {
            self.changes.clone().cached(filling()).into_any_element()
        } else {
            self.details.clone().cached(filling()).into_any_element()
        };
        let preferences = SettingsStore::preferences(cx);
        let panels = h_resizable("repository-panels")
            .on_resize(|state, _, cx| {
                let sizes = state.read(cx).sizes().clone();
                remember_panel_widths(&sizes, cx);
            })
            .child(
                resizable_panel()
                    .visible(preferences.show_sidebar)
                    .size(px(sidebar_width(preferences)))
                    .size_range(px(SIDEBAR_MIN_WIDTH)..px(SIDEBAR_MAX_WIDTH))
                    .fixed()
                    .child(self.sidebar.clone().cached(filling())),
            )
            .child(resizable_panel().child(center))
            .child(
                resizable_panel()
                    .visible(preferences.show_details)
                    .size(px(details_width(preferences)))
                    .size_range(px(DETAILS_MIN_WIDTH)..px(DETAILS_MAX_WIDTH))
                    .fixed()
                    .child(side),
            );
        let toolbar_slot = StyleRefinement::default()
            .w_full()
            .h(px(TOOLBAR_HEIGHT))
            .flex_shrink_0();
        v_flex()
            .size_full()
            .child(self.toolbar.clone().cached(toolbar_slot))
            .children(render_pending_banner(&self.store, cx))
            .children(render_push_banner(&self.store, cx))
            .child(div().flex_1().overflow_hidden().child(panels))
    }
}

fn sidebar_width(preferences: &Preferences) -> f32 {
    saved_width(
        preferences.sidebar_width,
        SIDEBAR_WIDTH,
        SIDEBAR_MIN_WIDTH,
        SIDEBAR_MAX_WIDTH,
    )
}

fn details_width(preferences: &Preferences) -> f32 {
    saved_width(
        preferences.details_width,
        DETAILS_WIDTH,
        DETAILS_MIN_WIDTH,
        DETAILS_MAX_WIDTH,
    )
}

fn saved_width(saved: Option<u32>, default: f32, min: f32, max: f32) -> f32 {
    saved.map_or(default, |width| (width as f32).clamp(min, max))
}

fn remember_panel_widths(sizes: &[Pixels], cx: &mut App) {
    let preferences = SettingsStore::preferences(cx);
    let widths = resized_widths(sizes, preferences);
    if widths != (preferences.sidebar_width, preferences.details_width) {
        SettingsStore::update_preferences(cx, |preferences| {
            (preferences.sidebar_width, preferences.details_width) = widths;
        });
    }
}

fn resized_widths(sizes: &[Pixels], preferences: &Preferences) -> (Option<u32>, Option<u32>) {
    let width = |index: usize, shown: bool, saved: Option<u32>| {
        sizes
            .get(index)
            .filter(|_| shown)
            .map(|size| size.as_f32().round() as u32)
            .or(saved)
    };
    (
        width(0, preferences.show_sidebar, preferences.sidebar_width),
        width(2, preferences.show_details, preferences.details_width),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panels_open_at_the_saved_widths_kept_within_their_limits() {
        let mut preferences = Preferences::default();
        assert_eq!(sidebar_width(&preferences), SIDEBAR_WIDTH);
        assert_eq!(details_width(&preferences), DETAILS_WIDTH);

        preferences.sidebar_width = Some(200);
        preferences.details_width = Some(450);
        assert_eq!(sidebar_width(&preferences), 200.);
        assert_eq!(details_width(&preferences), 450.);

        preferences.sidebar_width = Some(10);
        preferences.details_width = Some(5000);
        assert_eq!(sidebar_width(&preferences), SIDEBAR_MIN_WIDTH);
        assert_eq!(details_width(&preferences), DETAILS_MAX_WIDTH);
    }

    #[test]
    fn a_resize_keeps_the_widths_of_the_shown_side_panels() {
        let mut preferences = Preferences::default();
        let sizes = [px(212.4), px(700.), px(333.6)];
        assert_eq!(resized_widths(&sizes, &preferences), (Some(212), Some(334)));

        preferences.show_details = false;
        preferences.details_width = Some(420);
        assert_eq!(resized_widths(&sizes, &preferences), (Some(212), Some(420)));

        preferences.show_sidebar = false;
        assert_eq!(resized_widths(&sizes, &preferences), (None, Some(420)));
    }
}
