use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Icon, Sizable, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{App, Div, Entity, ParentElement, Styled, div, px};

use crate::git::PendingOperation;
use crate::theme::{Palette, mix};
use crate::ui::clickable::Clickable;
use crate::ui::repository::dialogs::confirm;
use crate::ui::repository::presence::BANNER_HEIGHT;
use crate::ui::repository::store::RepositoryStore;

#[derive(Clone, Copy)]
pub struct PendingNotice {
    pending: PendingOperation,
    conflicts: usize,
}

impl PendingNotice {
    pub fn of(store: &RepositoryStore) -> Option<Self> {
        let snapshot = store.snapshot();
        Some(Self {
            pending: snapshot.pending?,
            conflicts: snapshot.status.conflicted.len(),
        })
    }
}

pub fn render_pending_banner(
    store: &Entity<RepositoryStore>,
    notice: PendingNotice,
    busy: bool,
    cx: &App,
) -> Div {
    let palette = Palette::of(cx);
    let PendingNotice { pending, conflicts } = notice;
    let hint = match conflicts {
        0 => "is in progress, continue to finish it.".to_string(),
        1 => "is in progress, resolve 1 conflicted file to continue.".to_string(),
        count => format!("is in progress, resolve {count} conflicted files to continue."),
    };
    let skip_store = store.clone();
    let abort_store = store.clone();
    let continue_store = store.clone();

    h_flex()
        .h(px(BANNER_HEIGHT))
        .flex_shrink_0()
        .px_3()
        .gap_2()
        .bg(mix(palette.panel, palette.conflicted, 0.18))
        .border_b_1()
        .border_color(palette.separator)
        .text_sm()
        .text_color(palette.text_strong)
        .child(
            Icon::new(IconName::TriangleAlert)
                .small()
                .text_color(palette.conflicted),
        )
        .child(div().flex_1().child(format!("{} {hint}", pending.label())))
        .when(pending.can_skip(), |banner| {
            banner.child(
                Button::new("skip-operation")
                    .small()
                    .label("Skip")
                    .clickable_when(!busy)
                    .on_click(move |_, window, cx| {
                        let store = skip_store.clone();
                        confirm(
                            "Skip the commit",
                            "Skip the commit being applied and discard its changes, \
                             including resolved conflicts? This cannot be undone."
                                .to_string(),
                            "Skip",
                            window,
                            cx,
                            move |cx| store.update(cx, |store, cx| store.skip_operation(cx)),
                        );
                    }),
            )
        })
        .child(
            Button::new("abort-operation")
                .small()
                .danger()
                .label("Abort")
                .clickable_when(!busy)
                .on_click(move |_, window, cx| {
                    let store = abort_store.clone();
                    confirm(
                        "Abort the operation",
                        format!(
                            "{} is in progress. Abort it and discard its changes, \
                             including resolved conflicts? This cannot be undone.",
                            pending.label()
                        ),
                        "Abort",
                        window,
                        cx,
                        move |cx| store.update(cx, |store, cx| store.abort_operation(cx)),
                    );
                }),
        )
        .child(
            Button::new("continue-operation")
                .small()
                .primary()
                .label("Continue")
                .clickable_when(!busy && conflicts == 0)
                .on_click(move |_, _, cx| {
                    continue_store.update(cx, |store, cx| store.continue_operation(cx));
                }),
        )
}
