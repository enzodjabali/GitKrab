use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{StyledExt, v_flex};
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Window,
    div, px,
};

use crate::brand::{APP_NAME, logo};
use crate::settings::SettingsStore;
use crate::theme::Palette;
use crate::ui::profile_form::{ProfileForm, ProfileSubmitted};

const CARD_WIDTH: f32 = 420.;
const LOGO_SIZE: f32 = 72.;

pub struct Onboarding {
    form: Entity<ProfileForm>,
    _subscription: Subscription,
}

impl Onboarding {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let form = cx.new(|cx| ProfileForm::new(None, window, cx).submit_on_enter());
        form.update(cx, |form, cx| form.focus(window, cx));
        let subscription = cx.subscribe(&form, |_, _, event: &ProfileSubmitted, cx| {
            let ProfileSubmitted(draft, avatar) = event;
            let profile = SettingsStore::update(cx, |settings| settings.add_profile(draft));
            avatar.clone().apply(profile, cx);
        });
        Self {
            form,
            _subscription: subscription,
        }
    }
}

impl Render for Onboarding {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::of(cx);
        let form = self.form.clone();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .bg(palette.canvas)
            .child(
                v_flex()
                    .w(px(CARD_WIDTH))
                    .gap_4()
                    .p_6()
                    .rounded_lg()
                    .bg(palette.panel)
                    .border_1()
                    .border_color(palette.separator)
                    .child(
                        v_flex()
                            .gap_1()
                            .items_center()
                            .text_center()
                            .children(logo(px(LOGO_SIZE), window))
                            .child(
                                div()
                                    .pt_2()
                                    .text_xl()
                                    .font_semibold()
                                    .text_color(palette.text_strong)
                                    .child(format!("Welcome to {APP_NAME}")),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(palette.text_muted)
                                    .child("Create your first profile. A profile keeps its own tabs and commits with its own name and email."),
                            ),
                    )
                    .child(self.form.clone())
                    .child(
                        Button::new("create-profile")
                            .cursor_pointer()
                            .primary()
                            .label("Create profile")
                            .on_click(move |_, _, cx| {
                                form.update(cx, |form, cx| form.submit(cx));
                            }),
                    ),
            )
    }
}
