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
mod fold;
mod graph_canvas;
mod graph_view;
mod label_list;
mod menu_entries;
mod menus;
mod merge_tool;
mod pdf_view;
mod pending_banner;
mod presence;
mod push_banner;
mod rebase_dialog;
mod reference_drop;
mod sidebar;
mod sidebar_picks;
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
use crate::ui::open_folder;
use crate::watcher::RepositoryWatcher;

use changes_panel::ChangesPanel;
pub use commands::RepositoryCommand;
use details::DetailsPanel;
use dialogs::{open_diverged_dialog, open_upstream_dialog};
use diff_panel::DiffPanel;
use graph_view::GraphView;
use pending_banner::{PendingNotice, render_pending_banner};
use presence::{BANNER_HEIGHT, Presented};
use push_banner::render_push_banner;
use sidebar::Sidebar;
pub use store::forget_opened_files;
use store::{RejectedPush, RepositoryStore, Selection, StoreEvent};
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
    pending_notice: Presented<PendingNotice>,
    rejected_push: Presented<RejectedPush>,
    watching: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl RepositoryView {
    pub fn new(repository: Repository, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut view = Self::unwatched(repository, window, cx);
        view.watching = Some(Self::watch_for_changes(&view.store, cx));
        view
    }

    fn unwatched(repository: Repository, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = cx.new(|cx| RepositoryStore::new(repository, cx));
        let toolbar = cx.new(|cx| Toolbar::new(store.clone(), cx));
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
            pending_notice: Presented::default(),
            rejected_push: Presented::default(),
            watching: None,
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
        open_folder::in_file_manager(self.store.read(cx).repository().root(), cx);
    }

    pub fn open_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.store.read(cx).repository().root().to_path_buf();
        open_folder::in_terminal(root, window, cx);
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
            StoreEvent::UpstreamNeeded(branch) => {
                open_upstream_dialog(self.store.clone(), branch.clone(), window, cx);
            }
            StoreEvent::Diverged(diverged) => {
                open_diverged_dialog(self.store.clone(), diverged.clone(), window, cx);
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let busy = store.activity().is_some();
        let pending_notice = PendingNotice::of(store);
        let push_rejected = self.rejected_push.hold_changes(store.rejected_push());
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
        let pending_banner =
            self.pending_notice
                .sample(pending_notice, window, cx)
                .map(|(notice, appearance)| {
                    appearance.reveal(
                        BANNER_HEIGHT,
                        render_pending_banner(&self.store, *notice, busy, cx),
                    )
                });
        let push_banner =
            self.rejected_push
                .animate(push_rejected, window, cx)
                .map(|(rejected, appearance)| {
                    appearance.reveal(
                        BANNER_HEIGHT,
                        render_push_banner(&self.store, rejected, busy, cx),
                    )
                });
        v_flex()
            .size_full()
            .child(self.toolbar.clone().cached(toolbar_slot))
            .children(pending_banner)
            .children(push_banner)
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
    use gpui_kit::test::{TestQueryExt, TestWindowExt};
    use gpui_kit::{AnyWindowHandle, TestAppContext, WindowOptions};

    use super::*;
    use crate::git::test_support::TestRepository;
    use crate::settings::{ProfileDraft, Settings};
    use crate::{theme, ui};

    fn open_view(
        test: &TestRepository,
        cx: &mut TestAppContext,
    ) -> (AnyWindowHandle, Entity<RepositoryView>) {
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
            let repository = test.repository.clone();
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| RepositoryView::unwatched(repository, window, cx))
            })
            .unwrap()
        });
        cx.run_until_parked();
        opened
    }

    fn draw(handle: AnyWindowHandle, cx: &mut TestAppContext) {
        cx.update_window(handle, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
    }

    fn wait(milliseconds: u64, handle: AnyWindowHandle, cx: &mut TestAppContext) {
        cx.executor()
            .advance_clock(Duration::from_millis(milliseconds));
        draw(handle, cx);
    }

    fn push_banner_is_drawn(handle: AnyWindowHandle, cx: &mut TestAppContext) -> bool {
        cx.update_window(handle, |_, window, _| {
            window.try_find("cancel-rejected-push").is_some()
        })
        .unwrap()
    }

    #[gpui_kit::test]
    fn a_cancelled_push_banner_stays_drawn_until_its_exit_ends(cx: &mut TestAppContext) {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .push_branch("origin", "main", "main", true, false)
            .unwrap();
        let other = test.clone_remote();
        other.commit_file("b.txt", "b\n", "Remote");
        other
            .repository
            .push_branch("origin", "main", "main", false, false)
            .unwrap();
        test.commit_file("c.txt", "c\n", "Local");
        let (handle, view) = open_view(&test, cx);
        let store = cx.read(|cx| view.read(cx).store.clone());
        draw(handle, cx);
        assert!(!push_banner_is_drawn(handle, cx));

        store.update(cx, |store, cx| store.push(cx));
        cx.run_until_parked();
        draw(handle, cx);
        wait(200, handle, cx);
        assert!(push_banner_is_drawn(handle, cx));

        cx.update_window(handle, |_, window, cx| {
            window.click("cancel-rejected-push", cx)
        })
        .unwrap();
        assert!(cx.read(|cx| store.read(cx).rejected_push().is_none()));
        wait(60, handle, cx);
        assert!(push_banner_is_drawn(handle, cx));

        wait(100, handle, cx);
        assert!(!push_banner_is_drawn(handle, cx));
    }

    #[gpui_kit::test]
    fn double_clicking_a_diverged_remote_branch_offers_an_undoable_reset_to_it(
        cx: &mut TestAppContext,
    ) {
        let test = TestRepository::with_remote();
        test.commit_file("a.txt", "a\n", "First");
        test.repository
            .push_branch("origin", "main", "main", true, false)
            .unwrap();
        let other = test.clone_remote();
        other.commit_file("b.txt", "b\n", "Remote");
        other
            .repository
            .push_branch("origin", "main", "main", false, false)
            .unwrap();
        let local = test.commit_file("c.txt", "c\n", "Local");
        test.git(&["fetch", "--quiet", "origin"]);
        let remote_tip = test.repository.resolve("origin/main").unwrap();
        let (handle, view) = open_view(&test, cx);
        let store = cx.read(|cx| view.read(cx).store.clone());
        let origin_main =
            cx.read(|cx| store.read(cx).snapshot().references.remote_branches[0].clone());

        store.update(cx, |store, cx| {
            store.checkout_remote_branch(origin_main, cx)
        });
        cx.run_until_parked();
        wait(300, handle, cx);
        cx.update_window(handle, |_, window, cx| {
            assert!(window.try_find_by_label("Reset main").is_some());
            window.click("confirm", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(test.repository.head_id(), Some(remote_tip));
        assert_eq!(test.read("b.txt"), "b\n");

        store.update(cx, |store, cx| store.undo(cx));
        cx.run_until_parked();
        assert_eq!(test.repository.head_id(), Some(local));
        assert_eq!(test.read("c.txt"), "c\n");
    }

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
