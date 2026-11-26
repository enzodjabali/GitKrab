use gpui_kit::component::{StyledExt, TitleBar, h_flex, status_bar::StatusBar, v_flex};
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Window,
    div, px,
};

use crate::settings::SettingsStore;
use crate::theme::Palette;
use crate::ui::onboarding::Onboarding;
use crate::ui::profile_menu::ProfileMenu;
use crate::version::VERSION;

const APP_NAME: &str = "gitrsui";
const TOOLBAR_HEIGHT: f32 = 50.;

pub struct Workspace {
    title: SharedString,
    onboarding: Option<Entity<Onboarding>>,
}

impl Workspace {
    pub fn new(window: &mut Window, _cx: &mut Context<Self>) -> Self {
        window.set_window_title(APP_NAME);
        Self {
            title: APP_NAME.into(),
            onboarding: None,
        }
    }

    fn sync_onboarding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let has_profile = SettingsStore::get(cx).active_profile().is_some();
        if has_profile {
            self.onboarding = None;
        } else if self.onboarding.is_none() {
            self.onboarding = Some(cx.new(|cx| Onboarding::new(window, cx)));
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

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        h_flex()
            .h(px(TOOLBAR_HEIGHT))
            .flex_shrink_0()
            .px_3()
            .justify_end()
            .bg(palette.toolbar)
            .border_b_1()
            .border_color(palette.separator)
            .child(ProfileMenu)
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_onboarding(window, cx);
        let body = match &self.onboarding {
            Some(onboarding) => div().flex_1().child(onboarding.clone()).into_any_element(),
            None => v_flex()
                .flex_1()
                .child(self.render_toolbar(cx))
                .child(self.render_content(cx))
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .child(self.render_title_bar(cx))
            .child(body)
            .child(self.render_status_bar())
    }
}
