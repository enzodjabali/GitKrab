use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::actions::Cancel;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::dialog::{Dialog, DialogAction, DialogClose, DialogFooter};
use gpui_kit::component::form::{field, v_form};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::{
    App, AppContext, Context, Div, Entity, Focusable, InteractiveElement, IntoElement, KeyBinding,
    ParentElement, Render, SharedString, Styled, Window, div, px,
};

use crate::theme::Palette;

const PROMPT_WIDTH: f32 = 420.;
const CLOSE_BUTTON_OUTSET: f32 = 8.;
const DISMISS_CONTEXT: &str = "DialogDismiss";

pub fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("enter", Cancel, Some(DISMISS_CONTEXT))]);
}

fn dismiss_control(close: DialogClose) -> Div {
    div().key_context(DISMISS_CONTEXT).child(close)
}

pub fn confirm_footer(confirm_label: &'static str) -> DialogFooter {
    choice_footer(confirm_label, ButtonVariant::Primary)
}

pub fn destructive_footer(confirm_label: &'static str) -> DialogFooter {
    choice_footer(confirm_label, ButtonVariant::Danger)
}

fn choice_footer(confirm_label: &'static str, variant: ButtonVariant) -> DialogFooter {
    DialogFooter::new()
        .child(dismiss_control(
            DialogClose::new().trigger(|button| button.cursor_pointer().label("Cancel")),
        ))
        .child(div().child(DialogAction::new().child(confirm_button(confirm_label, variant))))
}

fn confirm_button(label: &'static str, variant: ButtonVariant) -> Button {
    let clicked = Cell::new(false);
    Button::new("confirm")
        .cursor_pointer()
        .with_variant(variant)
        .label(label)
        .on_click(move |_, _, cx| {
            if clicked.replace(true) {
                cx.stop_propagation();
            }
        })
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
                .child(
                    dismiss_control(DialogClose::new().trigger(|button| {
                        button
                            .cursor_pointer()
                            .small()
                            .ghost()
                            .icon(IconName::Close)
                            .accessibility_label("Close")
                    }))
                    .flex_shrink_0()
                    .mr(px(-CLOSE_BUTTON_OUTSET)),
                ),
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

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use gpui_kit::component::WindowExt;
    use gpui_kit::test::{TestAppContextExt, TestQueryExt, TestWindowExt};
    use gpui_kit::{
        AnyWindowHandle, App, AppContext, ClickEvent, Context, IntoElement, Render, TestAppContext,
        Window, WindowOptions, div,
    };

    use super::{TitleWithClose, confirm_footer, destructive_footer};
    use crate::ui;

    type Confirmations = Rc<Cell<usize>>;

    struct Host;

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    fn counting(
        confirmations: &Confirmations,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) -> bool + 'static {
        let confirmations = confirmations.clone();
        move |_, _, _| {
            confirmations.set(confirmations.get() + 1);
            true
        }
    }

    fn open_alert(confirmations: Confirmations, window: &mut Window, cx: &mut App) {
        window.open_alert_dialog(cx, move |alert, _, _| {
            alert
                .title("Discard all changes")
                .footer(destructive_footer("Discard all"))
                .on_ok(counting(&confirmations))
        });
    }

    fn open_dialog_with_close(confirmations: Confirmations, window: &mut Window, cx: &mut App) {
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title_with_close("Create branch")
                .footer(confirm_footer("Create branch"))
                .on_ok(counting(&confirmations))
        });
    }

    fn open_host(cx: &mut TestAppContext) -> AnyWindowHandle {
        cx.update(|cx| {
            ui::init(cx);
            let (handle, _) =
                gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Host))
                    .unwrap();
            handle
        })
    }

    async fn wait_for_dialog(handle: AnyWindowHandle, shown: bool, cx: &mut TestAppContext) {
        cx.wait_for(handle, Duration::from_secs(1), move |window, _| {
            window.try_find("dialog").is_some() == shown
        })
        .await;
    }

    async fn confirmations_after_enter(
        open: fn(Confirmations, &mut Window, &mut App),
        tabs: usize,
        focused: &str,
        cx: &mut TestAppContext,
    ) -> usize {
        let confirmations = Confirmations::default();
        let handle = open_host(cx);
        let opened = confirmations.clone();
        cx.update_window(handle, |_, window, cx| open(opened, window, cx))
            .unwrap();
        wait_for_dialog(handle, true, cx).await;
        cx.update_window(handle, |_, window, cx| {
            for _ in 0..tabs {
                window.press("tab", cx);
            }
            assert_eq!(window.find_by_label(focused).focused(), Some(true));
            window.press("enter", cx);
        })
        .unwrap();
        wait_for_dialog(handle, false, cx).await;
        confirmations.get()
    }

    #[gpui_kit::test]
    async fn enter_on_the_focused_cancel_button_closes_the_dialog(cx: &mut TestAppContext) {
        let confirmations = confirmations_after_enter(open_alert, 1, "Cancel", cx).await;
        assert_eq!(confirmations, 0);
    }

    #[gpui_kit::test]
    async fn enter_on_the_focused_close_button_closes_the_dialog(cx: &mut TestAppContext) {
        let confirmations = confirmations_after_enter(open_dialog_with_close, 1, "Close", cx).await;
        assert_eq!(confirmations, 0);
    }

    #[gpui_kit::test]
    async fn enter_on_the_focused_confirm_button_confirms_the_dialog(cx: &mut TestAppContext) {
        let confirmations = confirmations_after_enter(open_alert, 2, "Discard all", cx).await;
        assert_eq!(confirmations, 1);
    }
}
