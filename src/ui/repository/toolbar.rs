use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Anchor, App, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
    relative,
};

use crate::git::{Head, PullMode, short_id};
use crate::theme::Palette;
use crate::ui::profile_menu::ProfileMenu;
use crate::ui::repository::commands::RepositoryCommand;
use crate::ui::repository::store::RepositoryStore;

pub const TOOLBAR_HEIGHT: f32 = 50.;
const TOOL_WIDTH: f32 = 54.;
const CAPTION_LINE_HEIGHT: f32 = 1.25;

pub struct Toolbar {
    store: Entity<RepositoryStore>,
    _subscription: Subscription,
}

impl Toolbar {
    pub fn new(store: Entity<RepositoryStore>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            store,
            _subscription: subscription,
        }
    }
}

impl Render for Toolbar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        render_toolbar(&self.store, cx)
    }
}

fn render_toolbar(store: &Entity<RepositoryStore>, cx: &App) -> impl IntoElement {
    let palette = Palette::of(cx);
    let state = store.read(cx);
    let snapshot = state.snapshot();
    let branch = match &snapshot.head {
        Some(Head::Branch(name)) | Some(Head::Unborn(name)) => name.clone(),
        Some(Head::Detached(id)) => short_id(id).to_string(),
        None => String::new(),
    };
    let undo_tip = tip("Undo", state.undo_label());
    let redo_tip = tip("Redo", state.redo_label());
    let tool = |id, label, icon, tooltip: SharedString, command: RepositoryCommand| {
        Tool {
            id,
            label,
            icon,
            tooltip,
            command,
        }
        .render(store, state, &palette)
    };

    h_flex()
        .size_full()
        .px_3()
        .bg(palette.toolbar)
        .border_b_1()
        .border_color(palette.separator)
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_3()
                .child(caption(
                    "repository",
                    state.repository().name(),
                    FontWeight::SEMIBOLD,
                    &palette,
                ))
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
                    RepositoryCommand::Undo,
                ))
                .child(tool(
                    "redo",
                    "Redo",
                    IconName::Redo2,
                    redo_tip,
                    RepositoryCommand::Redo,
                ))
                .child(div().w_3())
                .child(tool(
                    "pull",
                    "Pull",
                    IconName::ArrowDownToLine,
                    "Pull (fast-forward if possible)".into(),
                    RepositoryCommand::Pull,
                ))
                .child(pull_menu(store))
                .child(tool(
                    "push",
                    "Push",
                    IconName::ArrowUpFromLine,
                    "Push".into(),
                    RepositoryCommand::Push,
                ))
                .child(div().w_3())
                .child(tool(
                    "branch",
                    "Branch",
                    IconName::GitBranchPlus,
                    "Create a branch here".into(),
                    RepositoryCommand::CreateBranch,
                ))
                .child(div().w_3())
                .child(tool(
                    "stash",
                    "Stash",
                    IconName::ArchiveRestore,
                    "Stash every change".into(),
                    RepositoryCommand::Stash,
                ))
                .child(tool(
                    "pop",
                    "Pop",
                    IconName::PackageOpen,
                    "Apply the latest stash and drop it".into(),
                    RepositoryCommand::PopStash,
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

fn caption(
    label: &'static str,
    value: String,
    weight: FontWeight,
    palette: &Palette,
) -> impl IntoElement {
    v_flex()
        .min_w_0()
        .line_height(relative(CAPTION_LINE_HEIGHT))
        .child(div().text_xs().text_color(palette.text_muted).child(label))
        .child(
            div()
                .truncate()
                .text_base()
                .font_weight(weight)
                .text_color(palette.text_strong)
                .child(value),
        )
}

fn branch_menu(store: &Entity<RepositoryStore>, current: String, cx: &App) -> impl IntoElement {
    let palette = Palette::of(cx);
    let store = store.clone();
    Button::new("branch-menu")
        .cursor_pointer()
        .ghost()
        .h_auto()
        .child(
            h_flex()
                .gap_2()
                .child(caption("branch", current, FontWeight::NORMAL, &palette))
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
        .cursor_pointer()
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

struct Tool {
    id: &'static str,
    label: &'static str,
    icon: IconName,
    tooltip: SharedString,
    command: RepositoryCommand,
}

impl Tool {
    fn render(
        self,
        store: &Entity<RepositoryStore>,
        state: &RepositoryStore,
        palette: &Palette,
    ) -> impl IntoElement + use<> {
        let store = store.clone();
        let command = self.command;
        let enabled = command.is_available(state);
        let tooltip = self.tooltip;
        let hover = palette.raised;
        let strong = palette.text_strong;
        v_flex()
            .id(self.id)
            .w(px(TOOL_WIDTH))
            .py_1()
            .gap_0p5()
            .items_center()
            .rounded_md()
            .text_xs()
            .text_color(palette.text_muted)
            .child(self.label)
            .child(Icon::new(self.icon).size_5())
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .when(enabled, |tool| {
                tool.cursor_pointer()
                    .hover(move |tool| tool.bg(hover).text_color(strong))
                    .on_click(move |_, window, cx| command.run(&store, window, cx))
            })
            .when(!enabled, |tool| tool.opacity(0.35))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::{AppContext, TestAppContext};

    use super::*;
    use crate::git::test_support::TestRepository;

    #[gpui_kit::test]
    fn redraws_whenever_the_repository_changes(cx: &mut TestAppContext) {
        let test = TestRepository::new();
        let store = cx.new(|cx| RepositoryStore::new(test.repository.clone(), cx));
        let toolbar = cx.new(|cx| Toolbar::new(store.clone(), cx));
        cx.run_until_parked();
        let notified = Rc::new(Cell::new(0));
        let _counting = cx.update(|cx| {
            let notified = notified.clone();
            cx.observe(&toolbar, move |_, _| notified.set(notified.get() + 1))
        });

        store.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();

        assert_eq!(notified.get(), 1);
    }
}
