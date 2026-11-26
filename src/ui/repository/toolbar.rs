use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Anchor, App, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::git::{Head, PullMode, short_id};
use crate::theme::Palette;
use crate::ui::profile_menu::ProfileMenu;
use crate::ui::repository::dialogs::open_create_branch_dialog;
use crate::ui::repository::store::RepositoryStore;

pub const TOOLBAR_HEIGHT: f32 = 50.;
const TOOL_WIDTH: f32 = 54.;

pub fn render_toolbar(store: &Entity<RepositoryStore>, cx: &App) -> impl IntoElement {
    let palette = Palette::of(cx);
    let state = store.read(cx);
    let snapshot = state.snapshot();
    let branch = match &snapshot.head {
        Some(Head::Branch(name)) | Some(Head::Unborn(name)) => name.clone(),
        Some(Head::Detached(id)) => short_id(id).to_string(),
        None => String::new(),
    };
    let has_remote = !snapshot.remotes.is_empty();
    let has_changes = !snapshot.status.is_clean();
    let has_stash = !snapshot.stashes.is_empty();
    let has_commits = snapshot.head_id.is_some();
    let undo_tip = tip("Undo", state.undo_label());
    let redo_tip = tip("Redo", state.redo_label());

    h_flex()
        .h(px(TOOLBAR_HEIGHT))
        .flex_shrink_0()
        .px_3()
        .bg(palette.toolbar)
        .border_b_1()
        .border_color(palette.separator)
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_3()
                .child(caption("repository", state.repository().name(), &palette))
                .child(
                    Icon::new(IconName::ChevronRight)
                        .small()
                        .text_color(palette.text_muted),
                )
                .child(branch_menu(store, branch, cx)),
        )
        .child(
            h_flex()
                .h_full()
                .gap_1()
                .child(tool(
                    "undo",
                    "Undo",
                    IconName::Undo2,
                    undo_tip,
                    state.can_undo(),
                    &palette,
                    store,
                    |store, _, cx| store.update(cx, |store, cx| store.undo(cx)),
                ))
                .child(tool(
                    "redo",
                    "Redo",
                    IconName::Redo2,
                    redo_tip,
                    state.can_redo(),
                    &palette,
                    store,
                    |store, _, cx| store.update(cx, |store, cx| store.redo(cx)),
                ))
                .child(div().w_3())
                .child(tool(
                    "pull",
                    "Pull",
                    IconName::ArrowDownToLine,
                    "Pull (fast-forward if possible)".into(),
                    has_remote,
                    &palette,
                    store,
                    |store, _, cx| {
                        store.update(cx, |store, cx| {
                            store.pull(PullMode::FastForwardIfPossible, cx)
                        })
                    },
                ))
                .child(pull_menu(store))
                .child(tool(
                    "push",
                    "Push",
                    IconName::ArrowUpFromLine,
                    "Push".into(),
                    has_remote,
                    &palette,
                    store,
                    |store, _, cx| store.update(cx, |store, cx| store.push(cx)),
                ))
                .child(div().w_3())
                .child(tool(
                    "branch",
                    "Branch",
                    IconName::GitBranchPlus,
                    "Create a branch here".into(),
                    has_commits,
                    &palette,
                    store,
                    |store, window, cx| {
                        open_create_branch_dialog(store.clone(), "HEAD".to_string(), window, cx)
                    },
                ))
                .child(div().w_3())
                .child(tool(
                    "stash",
                    "Stash",
                    IconName::ArchiveRestore,
                    "Stash every change".into(),
                    has_changes && has_commits,
                    &palette,
                    store,
                    |store, _, cx| store.update(cx, |store, cx| store.stash(cx)),
                ))
                .child(tool(
                    "pop",
                    "Pop",
                    IconName::PackageOpen,
                    "Apply the latest stash and drop it".into(),
                    has_stash,
                    &palette,
                    store,
                    |store, _, cx| {
                        store.update(cx, |store, cx| store.pop_stash("stash@{0}".to_string(), cx))
                    },
                )),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_3()
                .justify_end()
                .children(state.activity().map(|activity| {
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .text_color(palette.text_muted)
                        .child(Spinner::new().small())
                        .child(activity)
                }))
                .child(ProfileMenu),
        )
}

fn tip(action: &str, subject: Option<&'static str>) -> SharedString {
    match subject {
        Some(subject) => format!("{action} the {subject}").into(),
        None => format!("Nothing to {}", action.to_lowercase()).into(),
    }
}

fn caption(label: &'static str, value: String, palette: &Palette) -> impl IntoElement {
    v_flex()
        .min_w_0()
        .child(div().text_xs().text_color(palette.text_muted).child(label))
        .child(
            div()
                .truncate()
                .font_semibold()
                .text_color(palette.text_strong)
                .child(value),
        )
}

fn branch_menu(store: &Entity<RepositoryStore>, current: String, cx: &App) -> impl IntoElement {
    let palette = Palette::of(cx);
    let store = store.clone();
    Button::new("branch-menu")
        .ghost()
        .child(
            h_flex()
                .gap_2()
                .child(caption("branch", current, &palette))
                .child(
                    Icon::new(IconName::ChevronDown)
                        .small()
                        .text_color(palette.text_muted),
                ),
        )
        .dropdown_menu(move |menu, _, cx| {
            let branches = &store.read(cx).snapshot().references.branches;
            let mut menu = menu.scrollable(true).max_h(px(420.)).label("Check out");
            for branch in branches {
                let store = store.clone();
                let name = branch.name.clone();
                menu = menu.item(
                    PopupMenuItem::new(branch.name.clone())
                        .checked(branch.is_head)
                        .disabled(branch.is_head)
                        .on_click(move |_, _, cx| {
                            let name = name.clone();
                            store.update(cx, |store, cx| store.checkout_branch(name, cx));
                        }),
                );
            }
            menu
        })
}

fn pull_menu(store: &Entity<RepositoryStore>) -> impl IntoElement {
    let store = store.clone();
    Button::new("pull-menu")
        .ghost()
        .xsmall()
        .icon(IconName::ChevronDown)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let fetch_store = store.clone();
            let mut menu = menu.item(PopupMenuItem::new("Fetch all").on_click(move |_, _, cx| {
                fetch_store.update(cx, |store, cx| store.fetch(cx));
            }));
            menu = menu.separator();
            for mode in [
                PullMode::FastForwardIfPossible,
                PullMode::FastForwardOnly,
                PullMode::Rebase,
            ] {
                let store = store.clone();
                menu = menu.item(PopupMenuItem::new(mode.label()).on_click(move |_, _, cx| {
                    store.update(cx, |store, cx| store.pull(mode, cx));
                }));
            }
            menu
        })
}

#[allow(clippy::too_many_arguments)]
fn tool(
    id: &'static str,
    label: &'static str,
    icon: IconName,
    tooltip: SharedString,
    enabled: bool,
    palette: &Palette,
    store: &Entity<RepositoryStore>,
    on_click: fn(&Entity<RepositoryStore>, &mut Window, &mut App),
) -> impl IntoElement {
    let store = store.clone();
    let hover = palette.raised;
    let strong = palette.text_strong;
    v_flex()
        .id(id)
        .w(px(TOOL_WIDTH))
        .py_1()
        .gap_0p5()
        .items_center()
        .rounded_md()
        .text_xs()
        .text_color(palette.text_muted)
        .child(label)
        .child(Icon::new(icon).size_5())
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .when(enabled, |tool| {
            tool.cursor_pointer()
                .hover(move |tool| tool.bg(hover).text_color(strong))
                .on_click(move |_, window, cx| on_click(&store, window, cx))
        })
        .when(!enabled, |tool| tool.opacity(0.35))
}
