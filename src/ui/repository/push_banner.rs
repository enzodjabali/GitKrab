use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::{Icon, Sizable, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{App, Entity, IntoElement, ParentElement, Styled, div, px};

use crate::git::PullMode;
use crate::theme::{Palette, mix};
use crate::ui::clickable::Clickable;
use crate::ui::repository::store::RepositoryStore;

const BANNER_HEIGHT: f32 = 40.;

pub fn render_push_banner(
    store: &Entity<RepositoryStore>,
    cx: &App,
) -> Option<impl IntoElement + use<>> {
    let palette = Palette::of(cx);
    let state = store.read(cx);
    let rejected = state.rejected_push()?;
    let busy = state.activity().is_some();
    let pull_store = store.clone();
    let force_store = store.clone();
    let cancel_store = store.clone();

    Some(
        h_flex()
            .h(px(BANNER_HEIGHT))
            .flex_shrink_0()
            .px_3()
            .gap_2()
            .bg(mix(palette.panel, palette.accent, 0.18))
            .border_b_1()
            .border_color(palette.separator)
            .text_sm()
            .text_color(palette.text_strong)
            .child(
                Icon::new(IconName::ArrowUpFromLine)
                    .small()
                    .text_color(palette.accent),
            )
            .child(div().flex_1().child(rejected.message()))
            .when(rejected.can_pull(), |banner| {
                banner.child(
                    palette
                        .stage
                        .paint(Button::new("pull-rejected-push").small(), cx)
                        .label(PullMode::FastForwardIfPossible.label())
                        .clickable_when(!busy)
                        .on_click(move |_, _, cx| {
                            pull_store.update(cx, |store, cx| store.pull_after_rejected_push(cx));
                        }),
                )
            })
            .child(
                palette
                    .unstage
                    .paint(Button::new("force-rejected-push").small(), cx)
                    .label("Force Push")
                    .clickable_when(!busy)
                    .on_click(move |_, _, cx| {
                        force_store.update(cx, |store, cx| store.force_rejected_push(cx));
                    }),
            )
            .child(
                Button::new("cancel-rejected-push")
                    .small()
                    .label("Cancel")
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        cancel_store.update(cx, |store, cx| store.dismiss_rejected_push(cx));
                    }),
            ),
    )
}
