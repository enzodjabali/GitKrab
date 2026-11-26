use gpui_kit::component::{StyledExt, h_flex, v_flex};
use gpui_kit::{Context, IntoElement, ParentElement, Render, Styled, Window, div, px};

use crate::git::Repository;
use crate::theme::Palette;
use crate::ui::profile_menu::ProfileMenu;

pub const TOOLBAR_HEIGHT: f32 = 50.;

pub struct RepositoryView {
    repository: Repository,
}

impl RepositoryView {
    pub fn new(repository: Repository) -> Self {
        Self { repository }
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        h_flex()
            .h(px(TOOLBAR_HEIGHT))
            .flex_shrink_0()
            .px_3()
            .justify_between()
            .bg(palette.toolbar)
            .border_b_1()
            .border_color(palette.separator)
            .child(
                v_flex()
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.text_muted)
                            .child("repository"),
                    )
                    .child(
                        div()
                            .font_semibold()
                            .text_color(palette.text_strong)
                            .child(self.repository.name()),
                    ),
            )
            .child(ProfileMenu)
    }
}

impl Render for RepositoryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        v_flex().size_full().child(self.render_toolbar(cx)).child(
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .bg(palette.canvas)
                .text_color(palette.text_muted)
                .child(self.repository.root().display().to_string()),
        )
    }
}
