use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::dialog::{Dialog, DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::form::{field, v_form};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::{
    App, AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Render, SharedString,
    Styled, Window, div, px,
};

use crate::theme::Palette;

const PROMPT_WIDTH: f32 = 420.;
const CLOSE_BUTTON_OUTSET: f32 = 8.;

pub fn confirm_footer(confirm_label: &'static str) -> DialogFooter {
    choice_footer(confirm_label, ButtonVariant::Primary)
}

pub fn destructive_footer(confirm_label: &'static str) -> DialogFooter {
    choice_footer(confirm_label, ButtonVariant::Danger)
}

fn choice_footer(confirm_label: &'static str, variant: ButtonVariant) -> DialogFooter {
    DialogFooter::new()
        .child(
            div().child(
                DialogClose::new().trigger(|button| button.cursor_pointer().label("Cancel")),
            ),
        )
        .child(
            div().child(
                DialogAction::new().child(
                    Button::new("confirm")
                        .cursor_pointer()
                        .with_variant(variant)
                        .label(confirm_label),
                ),
            ),
        )
}

pub trait TitleWithClose {
    fn title_with_close(self, title: impl Into<SharedString>) -> Self;
}

impl TitleWithClose for Dialog {
    fn title_with_close(self, title: impl Into<SharedString>) -> Self {
        self.close_button(false).title(
            h_flex()
                .w_full()
                .gap_2()
                .justify_between()
                .child(div().min_w_0().child(title.into()))
                .child(div().flex_shrink_0().mr(px(-CLOSE_BUTTON_OUTSET)).child(
                    DialogClose::new().trigger(|button| {
                        button
                            .cursor_pointer()
                            .small()
                            .ghost()
                            .icon(IconName::Close)
                            .accessibility_label("Close")
                    }),
                )),
        )
    }
}

pub struct TextPrompt {
    pub title: &'static str,
    pub label: &'static str,
    pub value: String,
    pub confirm_label: &'static str,
}

pub fn open_text_prompt(
    prompt: TextPrompt,
    window: &mut Window,
    cx: &mut App,
    on_submit: impl Fn(&str, &mut Window, &mut App) -> Result<(), SharedString> + 'static,
) {
    let view = cx.new(|cx| TextPromptView::new(prompt.label, &prompt.value, window, cx));
    let needs_focus = Cell::new(true);
    let on_submit = Rc::new(on_submit);
    window.open_dialog(cx, move |dialog, window, cx| {
        if needs_focus.replace(false) {
            view.read(cx).input.focus_handle(cx).focus(window, cx);
        }
        let submitted_view = view.clone();
        let on_submit = on_submit.clone();
        dialog
            .title_with_close(prompt.title)
            .width(px(PROMPT_WIDTH))
            .child(view.clone())
            .on_ok(move |_, window, cx| {
                let value = submitted_view.read(cx).input.read(cx).value();
                let outcome = if value.trim().is_empty() {
                    Err("Enter a value".into())
                } else {
                    on_submit(value.trim(), window, cx)
                };
                let accepted = outcome.is_ok();
                submitted_view.update(cx, |view, cx| {
                    view.error = outcome.err();
                    cx.notify();
                });
                accepted
            })
            .footer(confirm_footer(prompt.confirm_label))
    });
}

struct TextPromptView {
    label: &'static str,
    input: Entity<InputState>,
    error: Option<SharedString>,
}

impl TextPromptView {
    fn new(label: &'static str, value: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(value.to_string()));
        Self {
            label,
            input,
            error: None,
        }
    }
}

impl Render for TextPromptView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let danger = Palette::of(cx).danger;
        v_flex()
            .gap_2()
            .child(v_form().child(field().label(self.label).child(Input::new(&self.input))))
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_sm().text_color(danger).child(error)),
            )
    }
}
