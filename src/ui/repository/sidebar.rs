use std::collections::HashSet;
use std::f32::consts::FRAC_PI_2;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{
    ActiveTheme, Icon, Sizable, VirtualList, VirtualListScrollHandle, h_flex, v_flex,
    v_virtual_list,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, SharedString, Size, StatefulInteractiveElement, Styled,
    Subscription, Window, div, px, radians, size,
};

use crate::git::{Submodule, SubmoduleState};
use crate::settings::SettingsStore;
use crate::theme::Palette;
use crate::ui::repository::dialogs::open_add_remote_dialog;
use crate::ui::repository::menus::{
    branch_menu, remote_branch_menu, remote_menu, stash_menu, submodule_menu, tag_menu,
    visibility_items,
};
use crate::ui::repository::reference_drop::with_reference_drop;
use crate::ui::repository::sidebar_fold::{Fold, FoldBlock, SidebarItem};
use crate::ui::repository::sidebar_rows::{
    Section, SidebarIndex, SidebarReference, SidebarRow, SidebarSource,
};
use crate::ui::repository::store::{RepositoryStore, Selection};

const ROW_HEIGHT: f32 = 24.;
const INDENT: f32 = 14.;
const ROW_GROUP: &str = "sidebar-row";
const HIDDEN_OPACITY: f32 = 0.45;

pub struct Sidebar {
    store: Entity<RepositoryStore>,
    filter: Entity<InputState>,
    collapsed: HashSet<String>,
    index: SidebarIndex,
    indexed_revision: usize,
    rows: Vec<SidebarRow>,
    row_sizes: Rc<Vec<Size<Pixels>>>,
    fold: Option<Fold>,
    scroll_handle: VirtualListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl Sidebar {
    pub fn new(
        store: Entity<RepositoryStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter branches and tags"));
        let subscriptions = vec![
            cx.observe(&store, |sidebar, _, cx| sidebar.follow_store(cx)),
            cx.subscribe(&filter, |sidebar, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    sidebar.rebuild(cx);
                }
            }),
        ];
        let (index, indexed_revision) = index_of(&store, cx);
        let mut sidebar = Self {
            store,
            filter,
            collapsed: HashSet::new(),
            index,
            indexed_revision,
            rows: Vec::new(),
            row_sizes: Rc::default(),
            fold: None,
            scroll_handle: VirtualListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        sidebar.rebuild(cx);
        sidebar
    }

    fn follow_store(&mut self, cx: &mut Context<Self>) {
        let revision = self.store.read(cx).snapshot_revisions().references;
        if revision != self.indexed_revision {
            (self.index, self.indexed_revision) = index_of(&self.store, cx);
            self.rebuild(cx);
        }
        cx.notify();
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let filter = self.filter.read(cx).value();
        self.rows = self.index.rows(&filter, &self.collapsed);
        self.row_sizes = Rc::new(vec![row_size(ROW_HEIGHT); self.rows.len()]);
        self.fold = None;
        cx.notify();
    }

    fn toggle(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.collapsed.remove(key) {
            self.collapsed.insert(key.to_string());
        }
        let interrupted = self.fold.take();
        let previous = std::mem::take(&mut self.rows);
        self.rebuild(cx);
        if !cx.reduce_motion() {
            let now = cx.background_executor().now();
            let visible_rows = self.visible_rows();
            self.fold = Fold::new(key, previous, &self.rows, visible_rows, interrupted, now);
        }
    }

    fn visible_rows(&self) -> f32 {
        let viewport = self.scroll_handle.bounds().size.height - self.scroll_handle.offset().y;
        f32::from(viewport) / ROW_HEIGHT
    }

    fn advance_fold(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(fold) = &mut self.fold else {
            return;
        };
        let now = cx.background_executor().now();
        if cx.reduce_motion() || fold.advance(now, &cx.theme().motion_tokens().easing_move) {
            self.fold = None;
        } else {
            window.request_animation_frame();
        }
    }

    fn item_sizes(&self) -> Rc<Vec<Size<Pixels>>> {
        let Some(fold) = &self.fold else {
            return self.row_sizes.clone();
        };
        let mut sizes = vec![row_size(ROW_HEIGHT); fold.item_count(self.rows.len())];
        sizes[fold.item_index()] = row_size(fold.height() * ROW_HEIGHT);
        Rc::new(sizes)
    }

    fn openness_of(&self, key: &str, expanded: bool) -> f32 {
        match &self.fold {
            Some(fold) if fold.key() == key => fold.openness(),
            _ if expanded => 1.,
            _ => 0.,
        }
    }

    fn reveal(&mut self, reference: &SidebarReference, cx: &mut Context<Self>) {
        if let Some(target) = reference.target() {
            let target = target.to_string();
            self.store
                .update(cx, |store, cx| store.reveal_commit(target, cx));
        }
    }

    fn open_submodule(&mut self, submodule: &Submodule, cx: &mut Context<Self>) {
        if submodule.state != SubmoduleState::Uninitialized {
            let root = self.store.read(cx).repository().root();
            let path = root.join(&submodule.path);
            SettingsStore::update_profile(cx, |profile| profile.open_repository(&path));
        }
    }

    fn activate(&mut self, reference: &SidebarReference, cx: &mut Context<Self>) {
        if let SidebarReference::Submodule(submodule) = reference {
            self.open_submodule(submodule, cx);
            return;
        }
        self.store.update(cx, |store, cx| match reference {
            SidebarReference::Branch(branch) if !branch.is_head => {
                store.checkout_branch(branch.name.clone(), cx)
            }
            SidebarReference::RemoteBranch(branch) => {
                store.checkout_remote_branch(branch.clone(), cx)
            }
            _ => {}
        });
    }

    fn render_items(
        &mut self,
        range: Range<usize>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let palette = Palette::of(cx);
        let selected = match self.store.read(cx).selection() {
            Selection::Commit(id) => Some(id.clone()),
            _ => None,
        };
        let selected = selected.as_deref();
        range
            .filter_map(|item| {
                match self
                    .fold
                    .as_ref()
                    .map_or(SidebarItem::Row(item), |fold| fold.item(item))
                {
                    SidebarItem::Row(index) => {
                        Some(self.render_row(index, self.rows.get(index)?, selected, &palette, cx))
                    }
                    SidebarItem::Fold => self.render_fold(selected, &palette, cx),
                }
            })
            .collect()
    }

    fn render_fold(
        &self,
        selected: Option<&str>,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let fold = self.fold.as_ref()?;
        let block = div()
            .h(px(fold.height() * ROW_HEIGHT))
            .overflow_hidden()
            .opacity(fold.openness());
        Some(match fold.block() {
            FoldBlock::Revealed(indices) => block
                .children(indices.filter_map(|index| {
                    Some(self.render_row(index, self.rows.get(index)?, selected, palette, cx))
                }))
                .into_any_element(),
            FoldBlock::Leaving(rows) => block
                .id("sidebar-leaving-rows")
                .relative()
                .children(rows.iter().enumerate().map(|(offset, row)| {
                    self.render_row(fold.item_index() + offset, row, selected, palette, cx)
                }))
                .child(div().absolute().inset_0().block_mouse_except_scroll())
                .into_any_element(),
        })
    }

    fn render_row(
        &self,
        index: usize,
        row: &SidebarRow,
        selected: Option<&str>,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        match row {
            SidebarRow::Section {
                section,
                shown,
                total,
                expanded,
            } => self.render_section(*section, *shown, *total, *expanded, palette, cx),
            SidebarRow::Group {
                key,
                label,
                depth,
                expanded,
                is_remote,
            } => self.render_group(
                index, key, label, *depth, *expanded, *is_remote, palette, cx,
            ),
            SidebarRow::Reference {
                reference,
                label,
                depth,
            } => {
                let is_selected = reference
                    .target()
                    .is_some_and(|target| selected == Some(target));
                self.render_reference(index, reference, label, *depth, is_selected, palette, cx)
            }
        }
    }

    fn render_section(
        &self,
        section: Section,
        shown: usize,
        total: usize,
        expanded: bool,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let icon = match section {
            Section::Local => IconName::Laptop,
            Section::Remote => IconName::Cloud,
            Section::Stashes => IconName::Archive,
            Section::Tags => IconName::Tag,
            Section::Submodules => IconName::Package,
        };
        h_flex()
            .id(section.key())
            .w_full()
            .h(px(ROW_HEIGHT))
            .px_2()
            .gap_2()
            .bg(palette.panel_header)
            .border_b_1()
            .border_color(palette.separator)
            .cursor_pointer()
            .text_sm()
            .text_color(palette.text)
            .child(Icon::new(icon).small().text_color(palette.text_muted))
            .child(div().flex_1().child(section.title()))
            .when(section == Section::Remote, |header| {
                let store = self.store.clone();
                header.child(
                    Button::new("add-remote")
                        .cursor_pointer()
                        .ghost()
                        .xsmall()
                        .icon(IconName::Plus)
                        .tooltip("Add a remote")
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            open_add_remote_dialog(store.clone(), window, cx);
                        }),
                )
            })
            .when(section == Section::Submodules, |header| {
                let store = self.store.clone();
                header.child(
                    Button::new("update-submodules")
                        .cursor_pointer()
                        .ghost()
                        .xsmall()
                        .icon(IconName::RefreshCw)
                        .tooltip("Update every submodule")
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            store.update(cx, |store, cx| store.update_submodules(None, cx));
                        }),
                )
            })
            .child(
                div()
                    .text_color(palette.count)
                    .child(format!("{shown}/{total}")),
            )
            .child(chevron(self.openness_of(section.key(), expanded), palette))
            .on_click(cx.listener(move |sidebar, _, _, cx| sidebar.toggle(section.key(), cx)))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_group(
        &self,
        index: usize,
        key: &str,
        label: &str,
        depth: usize,
        expanded: bool,
        is_remote: bool,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let icon = match (is_remote, expanded) {
            (true, _) => IconName::Globe,
            (false, true) => IconName::FolderOpen,
            (false, false) => IconName::Folder,
        };
        let openness = self.openness_of(key, expanded);
        let key = key.to_string();
        let row = row_frame(("sidebar-group", index), depth, palette)
            .child(chevron(openness, palette))
            .child(Icon::new(icon).small().text_color(palette.text_muted))
            .child(div().flex_1().truncate().child(label.to_string()))
            .on_click(cx.listener(move |sidebar, _, _, cx| sidebar.toggle(&key, cx)));
        let remote = self
            .store
            .read(cx)
            .snapshot()
            .remotes
            .iter()
            .find(|remote| is_remote && remote.name == label)
            .cloned();
        match remote {
            Some(remote) => {
                let store = self.store.clone();
                row.context_menu(move |menu, _, _| remote_menu(menu, &store, &remote))
                    .into_any_element()
            }
            None => row.into_any_element(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_reference(
        &self,
        index: usize,
        reference: &SidebarReference,
        label: &str,
        depth: usize,
        selected: bool,
        palette: &Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (icon, is_current, tracking) = match reference {
            SidebarReference::Branch(branch) => (
                if branch.is_head {
                    IconName::Check
                } else {
                    IconName::GitBranch
                },
                branch.is_head,
                tracking_summary(branch.ahead, branch.behind),
            ),
            SidebarReference::RemoteBranch(_) => (IconName::GitBranch, false, None),
            SidebarReference::Stash(_) => (IconName::Archive, false, None),
            SidebarReference::Tag(_) => (IconName::Tag, false, None),
            SidebarReference::Submodule(submodule) => (
                IconName::Package,
                false,
                submodule.state.label().map(SharedString::from),
            ),
        };
        let revealed = reference.clone();
        let activated = reference.clone();
        let menu_reference = reference.clone();
        let store = self.store.clone();
        let filter = self.store.read(cx).ref_filter();
        let key = reference.reference().filter(|_| !is_current);
        let is_shown = key.as_ref().is_none_or(|key| filter.shows(key));
        let menu_key = key.clone();
        let row = row_frame(("sidebar-reference", index), depth + 1, palette);
        let row = match reference.dragged() {
            Some(dragged) => with_reference_drop(row, &self.store, dragged, palette.drop_target),
            None => row,
        };
        row.group(ROW_GROUP)
            .when(is_current, |row| {
                row.bg(palette.current_branch)
                    .text_color(palette.text_strong)
            })
            .when(selected && !is_current, |row| row.bg(palette.selection))
            .when(!is_shown, |row| row.opacity(HIDDEN_OPACITY))
            .child(Icon::new(icon).small().text_color(palette.text_muted))
            .child(div().flex_1().truncate().child(label.to_string()))
            .children(tracking.map(|tracking| {
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(palette.text_muted)
                    .child(tracking)
            }))
            .children(key.map(|key| self.render_visibility_toggle(index, key, is_shown)))
            .on_click(cx.listener(move |sidebar, event: &ClickEvent, _, cx| {
                if event.click_count() > 1 {
                    sidebar.activate(&activated, cx);
                } else {
                    sidebar.reveal(&revealed, cx);
                }
            }))
            .context_menu(move |menu, window, cx| {
                let menu = match &menu_reference {
                    SidebarReference::Branch(branch) => {
                        branch_menu(menu, &store, branch, window, cx)
                    }
                    SidebarReference::RemoteBranch(branch) => {
                        remote_branch_menu(menu, &store, branch, window, cx)
                    }
                    SidebarReference::Stash(stash) => stash_menu(menu, &store, stash),
                    SidebarReference::Tag(tag) => tag_menu(menu, &store, tag, window, cx),
                    SidebarReference::Submodule(submodule) => {
                        submodule_menu(menu, &store, submodule, cx)
                    }
                };
                match &menu_key {
                    Some(key) => visibility_items(menu, &store, key, cx),
                    None => menu,
                }
            })
            .into_any_element()
    }

    fn render_visibility_toggle(
        &self,
        index: usize,
        key: String,
        is_shown: bool,
    ) -> impl IntoElement + use<> {
        let store = self.store.clone();
        let (icon, tooltip) = if is_shown {
            (IconName::Eye, "Hide in the graph")
        } else {
            (IconName::EyeOff, "Show in the graph")
        };
        div()
            .flex_shrink_0()
            .when(is_shown, |toggle| {
                toggle
                    .invisible()
                    .group_hover(ROW_GROUP, |toggle| toggle.visible())
            })
            .child(
                Button::new(("toggle-visibility", index))
                    .cursor_pointer()
                    .ghost()
                    .xsmall()
                    .icon(icon)
                    .tooltip(tooltip)
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        store.update(cx, |store, cx| store.toggle_hidden_reference(&key, cx));
                    }),
            )
    }

    fn render_filter_notice(&self, palette: &Palette, cx: &Context<Self>) -> impl IntoElement {
        let store = self.store.clone();
        h_flex()
            .h(px(ROW_HEIGHT))
            .flex_shrink_0()
            .px_2()
            .gap_2()
            .border_b_1()
            .border_color(palette.separator)
            .text_sm()
            .text_color(palette.text_muted)
            .child(Icon::new(IconName::EyeOff).small())
            .child(div().flex_1().truncate().child("The graph is filtered"))
            .child(
                Button::new("show-every-reference")
                    .cursor_pointer()
                    .ghost()
                    .small()
                    .label("Show all")
                    .on_click(cx.listener(move |_, _, _, cx| {
                        store.update(cx, |store, cx| store.show_every_reference(cx));
                    })),
            )
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.advance_fold(window, cx);
        let palette = Palette::of(cx);
        v_flex()
            .size_full()
            .bg(palette.panel)
            .child(
                div()
                    .p_2()
                    .border_b_1()
                    .border_color(palette.separator)
                    .child(
                        Input::new(&self.filter).small().cleanable(true).prefix(
                            Icon::new(IconName::Search)
                                .small()
                                .text_color(palette.text_muted),
                        ),
                    ),
            )
            .when(self.store.read(cx).ref_filter().is_active(), |sidebar| {
                sidebar.child(self.render_filter_notice(&palette, cx))
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .overflow_hidden()
                    .child(
                        scroll_every_wheel_vertically(v_virtual_list(
                            cx.entity(),
                            "sidebar-rows",
                            self.item_sizes(),
                            Self::render_items,
                        ))
                        .track_scroll(&self.scroll_handle)
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.scroll_handle),
            )
    }
}

fn index_of(store: &Entity<RepositoryStore>, cx: &App) -> (SidebarIndex, usize) {
    let store = store.read(cx);
    let snapshot = store.snapshot();
    let source = SidebarSource {
        references: &snapshot.references,
        remotes: &snapshot.remotes,
        stashes: &snapshot.stashes,
        submodules: &snapshot.submodules,
    };
    (
        SidebarIndex::new(&source),
        store.snapshot_revisions().references,
    )
}

fn row_frame(
    id: impl Into<gpui_kit::ElementId>,
    depth: usize,
    palette: &Palette,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let hover = palette.hover;
    h_flex()
        .id(id)
        .w_full()
        .h(px(ROW_HEIGHT))
        .pl(px(8. + depth as f32 * INDENT))
        .pr_2()
        .gap_2()
        .cursor_pointer()
        .text_sm()
        .text_color(palette.text)
        .hover(move |row| row.bg(hover))
}

fn scroll_every_wheel_vertically(mut list: VirtualList) -> VirtualList {
    list.style().restrict_scroll_to_axis = Some(false);
    list.overflow_x_hidden()
}

fn row_size(height: f32) -> Size<Pixels> {
    size(px(0.), px(height))
}

fn chevron(openness: f32, palette: &Palette) -> impl IntoElement {
    Icon::new(IconName::ChevronRight)
        .xsmall()
        .text_color(palette.text_muted)
        .rotate(radians(openness * FRAC_PI_2))
}

fn tracking_summary(ahead: usize, behind: usize) -> Option<SharedString> {
    let mut parts = Vec::new();
    if ahead > 0 {
        parts.push(format!("{ahead}\u{2191}"));
    }
    if behind > 0 {
        parts.push(format!("{behind}\u{2193}"));
    }
    (!parts.is_empty()).then(|| parts.join(" ").into())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui_kit::{
        AnyWindowHandle, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext,
        WindowOptions, point,
    };

    use super::*;
    use crate::git::test_support::TestRepository;
    use crate::settings::Settings;
    use crate::{theme, ui};

    fn open_sidebar(cx: &mut TestAppContext) -> (TestRepository, AnyWindowHandle, Entity<Sidebar>) {
        open_sidebar_with_branches(&["feature/login", "feature/search", "fix"], cx)
    }

    fn open_sidebar_with_branches(
        branches: &[&str],
        cx: &mut TestAppContext,
    ) -> (TestRepository, AnyWindowHandle, Entity<Sidebar>) {
        let test = TestRepository::new();
        test.commit_file("a.txt", "a\n", "First");
        for branch in branches {
            test.git(&["branch", branch]);
        }
        let (handle, sidebar) = cx.update(|cx| {
            ui::init(cx);
            theme::init(cx);
            SettingsStore::keep_in_memory(Settings::default(), cx);
            let store = cx.new(|cx| RepositoryStore::new(test.repository.clone(), cx));
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Sidebar::new(store, window, cx))
            })
            .unwrap()
        });
        cx.run_until_parked();
        draw(handle, cx);
        (test, handle, sidebar)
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

    fn rows(sidebar: &Entity<Sidebar>, cx: &TestAppContext) -> usize {
        cx.read(|cx| sidebar.read(cx).rows.len())
    }

    fn openness(sidebar: &Entity<Sidebar>, cx: &TestAppContext) -> Option<f32> {
        cx.read(|cx| sidebar.read(cx).fold.as_ref().map(Fold::openness))
    }

    #[gpui_kit::test]
    fn a_folded_section_keeps_its_rows_on_screen_until_the_fold_ends(cx: &mut TestAppContext) {
        let (_test, handle, sidebar) = open_sidebar(cx);
        assert_eq!(rows(&sidebar, cx), 8);

        sidebar.update(cx, |sidebar, cx| sidebar.toggle("local", cx));
        assert_eq!(rows(&sidebar, cx), 3);
        assert_eq!(openness(&sidebar, cx), Some(1.));
        assert_eq!(cx.read(|cx| sidebar.read(cx).item_sizes().len()), 4);

        wait(75, handle, cx);
        assert!(openness(&sidebar, cx).is_some_and(|openness| openness > 0. && openness < 1.));

        wait(100, handle, cx);
        assert_eq!(openness(&sidebar, cx), None);
        assert_eq!(rows(&sidebar, cx), 3);
    }

    #[gpui_kit::test]
    fn unfolding_midway_through_a_fold_turns_it_back_from_where_it_is(cx: &mut TestAppContext) {
        let (_test, handle, sidebar) = open_sidebar(cx);

        sidebar.update(cx, |sidebar, cx| sidebar.toggle("local/feature", cx));
        wait(50, handle, cx);
        let folded = openness(&sidebar, cx).unwrap();
        sidebar.update(cx, |sidebar, cx| sidebar.toggle("local/feature", cx));

        assert_eq!(rows(&sidebar, cx), 8);
        assert_eq!(openness(&sidebar, cx), Some(folded));
        wait(200, handle, cx);
        assert_eq!(openness(&sidebar, cx), None);
    }

    #[gpui_kit::test]
    fn rows_folding_away_ignore_the_pointer(cx: &mut TestAppContext) {
        let (_test, handle, sidebar) = open_sidebar(cx);
        let list = cx.read(|cx| sidebar.read(cx).scroll_handle.bounds());
        let row = |index: usize| {
            point(
                list.origin.x + px(40.),
                list.origin.y + px(ROW_HEIGHT * (index as f32 + 0.5)),
            )
        };
        let collapsed =
            |key: &str, cx: &TestAppContext| cx.read(|cx| sidebar.read(cx).collapsed.contains(key));

        sidebar.update(cx, |sidebar, cx| sidebar.toggle("local", cx));
        wait(10, handle, cx);
        VisualTestContext::from_window(handle, cx).simulate_click(row(1), Modifiers::none());
        assert!(!collapsed("local/feature", cx));
        assert!(openness(&sidebar, cx).is_some());

        wait(200, handle, cx);
        VisualTestContext::from_window(handle, cx).simulate_click(row(1), Modifiers::none());
        assert!(collapsed("remote", cx));
    }

    #[gpui_kit::test]
    fn new_rows_end_a_running_fold_at_once(cx: &mut TestAppContext) {
        let (_test, _handle, sidebar) = open_sidebar(cx);

        sidebar.update(cx, |sidebar, cx| {
            sidebar.toggle("local", cx);
            sidebar.rebuild(cx);
        });

        assert_eq!(openness(&sidebar, cx), None);
        assert_eq!(rows(&sidebar, cx), 3);
    }

    #[gpui_kit::test]
    fn sections_fold_at_once_when_motion_is_reduced(cx: &mut TestAppContext) {
        let (_test, _handle, sidebar) = open_sidebar(cx);
        cx.update(|cx| cx.set_reduce_motion(true));

        sidebar.update(cx, |sidebar, cx| sidebar.toggle("local", cx));

        assert_eq!(openness(&sidebar, cx), None);
        assert_eq!(rows(&sidebar, cx), 3);
    }

    #[gpui_kit::test]
    fn a_sideways_wheel_scrolls_the_rows_down_and_up(cx: &mut TestAppContext) {
        let branches: Vec<String> = (0..80).map(|index| format!("topic-{index}")).collect();
        let branches: Vec<&str> = branches.iter().map(String::as_str).collect();
        let (_test, handle, sidebar) = open_sidebar_with_branches(&branches, cx);
        let list = cx.read(|cx| sidebar.read(cx).scroll_handle.bounds());
        let scrolled = |cx: &TestAppContext| cx.read(|cx| sidebar.read(cx).scroll_handle.offset());
        let sideways_wheel = |lines: f32, cx: &mut TestAppContext| {
            VisualTestContext::from_window(handle, cx).simulate_event(ScrollEvent {
                position: list.center(),
                delta: ScrollDelta::Lines(point(lines, 0.)),
                ..Default::default()
            });
            draw(handle, cx);
        };

        sideways_wheel(-3., cx);
        let down = scrolled(cx);
        assert!(down.y < px(0.));
        assert_eq!(down.x, px(0.));

        sideways_wheel(1., cx);
        assert!(scrolled(cx).y > down.y);
        assert_eq!(scrolled(cx).x, px(0.));
    }
}
