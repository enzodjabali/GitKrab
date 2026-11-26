use gpui_kit::component::{StyledExt, TitleBar, h_flex, status_bar::StatusBar, v_flex};
use gpui_kit::{Context, IntoElement, ParentElement, Render, SharedString, Styled, Window, div};

use crate::theme::Palette;
use crate::version::VERSION;

const APP_NAME: &str = "gitrsui";

pub struct Workspace {
    title: SharedString,
}

impl Workspace {
    pub fn new(window: &mut Window, _cx: &mut Context<Self>) -> Self {
        window.set_window_title(APP_NAME);
        Self {
            title: APP_NAME.into(),
        }
    }

    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        TitleBar::new().child(
            h_flex()
                .flex_1()
                .justify_center()
                .text_sm()
                .text_color(palette.text_muted)
                .child(self.title.clone()),
        )
    }

    fn render_content(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .gap_2()
            .bg(palette.canvas)
            .child(
                div()
                    .text_2xl()
                    .font_semibold()
                    .text_color(palette.text_strong)
                    .child(APP_NAME),
            )
            .child(
                div()
                    .text_color(palette.text_muted)
                    .child("A Git client built with Rust and GPUI"),
            )
    }

    fn render_status_bar(&self) -> impl IntoElement {
        StatusBar::new().right(format!("{APP_NAME} {VERSION}"))
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .child(self.render_title_bar(cx))
            .child(self.render_content(cx))
            .child(self.render_status_bar())
    }
}
