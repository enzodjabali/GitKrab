use std::collections::HashSet;
use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription,
    UniformListScrollHandle, Window, div, px, uniform_list,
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
    scroll_handle: UniformListScrollHandle,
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
            scroll_handle: UniformListScrollHandle::new(),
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
        cx.notify();
    }

    fn toggle(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.collapsed.remove(key) {
            self.collapsed.insert(key.to_string());
        }
        self.rebuild(cx);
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

    fn render_rows(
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
        range
            .filter_map(|index| {
                let row = self.rows.get(index)?;
                Some(match row {
                    SidebarRow::Section {
                        section,
                        shown,
                        total,
                        expanded,
                    } => self.render_section(*section, *shown, *total, *expanded, &palette, cx),
                    SidebarRow::Group {
                        key,
                        label,
                        depth,
                        expanded,
                        is_remote,
                    } => self.render_group(
                        index, key, label, *depth, *expanded, *is_remote, &palette, cx,
                    ),
                    SidebarRow::Reference {
                        reference,
                        label,
                        depth,
                    } => {
                        let is_selected = reference
                            .target()
                            .is_some_and(|target| selected.as_deref() == Some(target));
                        self.render_reference(
                            index,
                            reference,
                            label,
                            *depth,
                            is_selected,
                            &palette,
                            cx,
                        )
                    }
                })
            })
            .collect()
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
            .child(chevron(expanded, palette))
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
        let key = key.to_string();
        let row = row_frame(("sidebar-group", index), depth, palette)
            .child(chevron(expanded, palette))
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                        uniform_list(
                            "sidebar-rows",
                            self.rows.len(),
                            cx.processor(Self::render_rows),
                        )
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

fn chevron(expanded: bool, palette: &Palette) -> impl IntoElement {
    let icon = if expanded {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    Icon::new(icon).xsmall().text_color(palette.text_muted)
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
