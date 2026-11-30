use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui_kit::component::WindowExt;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::v_flex;
use gpui_kit::{App, AppContext, ParentElement, SharedString, Styled, Window, div, px};

use crate::git::askpass::PromptRequest;
use crate::theme::Palette;
use crate::ui::dialog::{TitleWithClose, confirm_footer};

const DIALOG_WIDTH: f32 = 460.;
const ACCEPTED: &str = "yes";

type PendingRequest = Rc<RefCell<Option<PromptRequest>>>;

pub fn watch(requests: async_channel::Receiver<PromptRequest>, cx: &mut App) {
    cx.spawn(async move |cx| {
        while let Ok(request) = requests.recv().await {
            cx.update(|cx| show(request, cx));
        }
    })
    .detach();
}

fn show(request: PromptRequest, cx: &mut App) {
    let window = cx.active_window().or_else(|| cx.windows().first().copied());
    let Some(window) = window else {
        return;
    };
    window
        .update(cx, |_, window, cx| {
            if request.is_confirmation() {
                open_confirmation(request, window, cx);
            } else {
                open_prompt(request, window, cx);
            }
        })
        .ok();
}

fn answer(pending: &PendingRequest, answer: impl Into<String>) {
    if let Some(request) = pending.borrow_mut().take() {
        request.answer(answer.into());
    }
}

fn open_prompt(request: PromptRequest, window: &mut Window, cx: &mut App) {
    let prompt: SharedString = request.prompt.clone().into();
    let input = cx.new(|cx| InputState::new(window, cx).masked(request.is_secret()));
    let pending: PendingRequest = Rc::new(RefCell::new(Some(request)));
    let needs_focus = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if needs_focus.replace(false) {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        let palette = Palette::of(cx);
        let typed = input.clone();
        let accepted = pending.clone();
        let dismissed = pending.clone();
        dialog
            .title_with_close("Authentication required")
            .width(px(DIALOG_WIDTH))
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .text_color(palette.text)
                            .child(prompt.clone()),
                    )
                    .child(Input::new(&input)),
            )
            .on_ok(move |_, _, cx| {
                answer(&accepted, typed.read(cx).value());
                true
            })
            .on_cancel(move |_, _, _| {
                dismissed.borrow_mut().take();
                true
            })
            .footer(confirm_footer("Continue"))
    });
}

fn open_confirmation(request: PromptRequest, window: &mut Window, cx: &mut App) {
    let prompt: SharedString = request.prompt.clone().into();
    let pending: PendingRequest = Rc::new(RefCell::new(Some(request)));
    window.open_dialog(cx, move |dialog, _, cx| {
        let palette = Palette::of(cx);
        let accepted = pending.clone();
        let dismissed = pending.clone();
        dialog
            .title_with_close("Unknown host")
            .keyboard(false)
            .width(px(DIALOG_WIDTH))
            .child(
                div()
                    .text_sm()
                    .text_color(palette.text)
                    .child(prompt.clone()),
            )
            .on_ok(move |_, _, _| {
                answer(&accepted, ACCEPTED);
                true
            })
            .on_cancel(move |_, _, _| {
                dismissed.borrow_mut().take();
                true
            })
            .footer(confirm_footer("Trust this host"))
    });
}
