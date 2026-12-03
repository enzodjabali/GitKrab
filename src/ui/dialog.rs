use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::base::actions::Cancel;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants};
use gpui_kit::component::dialog::{
    AlertDialog, Dialog, DialogAction, DialogClose, DialogEntrance, DialogFooter,
};
use gpui_kit::component::form::{field, v_form};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme, Sizable, Theme, WindowExt, h_flex, v_flex};
use gpui_kit::{
    App, AppContext, Context, Div, Entity, Focusable, Global, Hsla, InteractiveElement,
    IntoElement, KeyBinding, ParentElement, Render, SharedString, Styled, Window, div, px,
};

use crate::theme::Palette;

const PROMPT_WIDTH: f32 = 420.;
const CLOSE_BUTTON_OUTSET: f32 = 8.;
const DISMISS_CONTEXT: &str = "DialogDismiss";
const ENTRANCE: DialogEntrance = DialogEntrance::FadeSlide;

pub fn init(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("enter", Cancel, Some(DISMISS_CONTEXT))]);
}

#[allow(clippy::disallowed_methods)]
pub fn open_dialog(
    window: &mut Window,
    cx: &mut App,
    build: impl Fn(Dialog, &mut Window, &mut App) -> Dialog + 'static,
) {
    let live_dialog = Backdrop::admit(cx);
    window.open_dialog(cx, move |dialog, window, cx| {
        live_dialog.fade_backdrop_in(window, cx);
        build(dialog.entrance(ENTRANCE), window, cx)
    });
}

#[allow(clippy::disallowed_methods)]
pub fn open_alert_dialog(
    window: &mut Window,
    cx: &mut App,
    build: impl Fn(AlertDialog, &mut Window, &mut App) -> AlertDialog + 'static,
) {
    let live_dialog = Backdrop::admit(cx);
    window.open_alert_dialog(cx, move |alert, window, cx| {
        live_dialog.fade_backdrop_in(window, cx);
        build(alert.entrance(ENTRANCE), window, cx)
    });
}

#[derive(Clone, Copy, Default)]
enum BackdropEntrance {
    #[default]
    Settled,
    Pending,
    Running(Instant),
}

#[derive(Default)]
struct Backdrop {
    live_dialogs: Rc<Cell<usize>>,
    entrance: BackdropEntrance,
    resting_color: Hsla,
    painted_color: Option<Hsla>,
}

impl Global for Backdrop {}

impl Backdrop {
    fn admit(cx: &mut App) -> LiveDialog {
        let backdrop = cx.default_global::<Self>();
        if backdrop.live_dialogs.get() == 0 {
            backdrop.entrance = BackdropEntrance::Pending;
        }
        backdrop.live_dialogs.set(backdrop.live_dialogs.get() + 1);
        LiveDialog(backdrop.live_dialogs.clone())
    }

    fn follow_entrance(window: &mut Window, cx: &mut App) {
        let started = match cx.try_global::<Self>().map(|backdrop| backdrop.entrance) {
            None | Some(BackdropEntrance::Settled) => return,
            Some(BackdropEntrance::Pending) => None,
            Some(BackdropEntrance::Running(started)) => Some(started),
        };
        let now = cx.background_executor().now();
        let started = started.unwrap_or(now);
        let elapsed = now.saturating_duration_since(started);
        let motion = cx.theme().motion_tokens();
        let settled = cx.reduce_motion() || elapsed >= motion.duration_normal;
        let visibility = if settled {
            1.
        } else {
            motion
                .easing_enter
                .sample(elapsed.as_secs_f32() / motion.duration_normal.as_secs_f32())
        };
        let shown_color = cx.theme().overlay;
        let backdrop = cx.global_mut::<Self>();
        if backdrop.painted_color != Some(shown_color) {
            backdrop.resting_color = shown_color;
        }
        let color = backdrop.resting_color.opacity(visibility);
        backdrop.painted_color = Some(color);
        backdrop.entrance = if settled {
            BackdropEntrance::Settled
        } else {
            BackdropEntrance::Running(started)
        };
        if color != shown_color {
            Theme::global_mut(cx).overlay = color;
        }
        if !settled {
            window.request_animation_frame();
        }
    }
}

struct LiveDialog(Rc<Cell<usize>>);

impl LiveDialog {
    fn fade_backdrop_in(&self, window: &mut Window, cx: &mut App) {
        Backdrop::follow_entrance(window, cx);
    }
}

impl Drop for LiveDialog {
    fn drop(&mut self) {
        self.0.set(self.0.get().saturating_sub(1));
    }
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
    open_dialog(window, cx, move |dialog, window, cx| {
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

    use gpui_kit::component::{ActiveTheme, WindowExt};
    use gpui_kit::test::{TestAppContextExt, TestQueryExt, TestWindowExt};
    use gpui_kit::{
        AnyWindowHandle, App, AppContext, ClickEvent, Context, Hsla, IntoElement, Pixels, Render,
        TestAppContext, Window, WindowOptions, div, px,
    };

    use super::{
        TitleWithClose, confirm_footer, destructive_footer, open_alert_dialog, open_dialog,
    };
    use crate::settings::Appearance;
    use crate::{theme, ui};

    type Confirmations = Rc<Cell<usize>>;
    type Opener = fn(Confirmations, &mut Window, &mut App);

    const EARLY: Duration = Duration::from_millis(45);
    const SETTLED: Duration = Duration::from_millis(200);
    const LONG_AFTER: Duration = Duration::from_secs(1);

    #[derive(Debug, PartialEq)]
    struct Surface {
        top: Pixels,
        shown: bool,
    }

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
        open_alert_dialog(window, cx, move |alert, _, _| {
            alert
                .title("Discard all changes")
                .footer(destructive_footer("Discard all"))
                .on_ok(counting(&confirmations))
        });
    }

    fn open_dialog_with_close(confirmations: Confirmations, window: &mut Window, cx: &mut App) {
        open_dialog(window, cx, move |dialog, _, _| {
            dialog
                .title_with_close("Create branch")
                .footer(confirm_footer("Create branch"))
                .on_ok(counting(&confirmations))
        });
    }

    fn open_host(cx: &mut TestAppContext) -> AnyWindowHandle {
        cx.update(|cx| {
            ui::init(cx);
            theme::init(cx);
            let (handle, _) =
                gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Host))
                    .unwrap();
            handle
        })
    }

    fn surface(handle: AnyWindowHandle, cx: &mut TestAppContext) -> Surface {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let surface = window.find("surface");
            Surface {
                top: surface.bounds().top(),
                shown: surface.visible(),
            }
        })
        .unwrap()
    }

    fn entrance(open: Opener, reduce_motion: bool, cx: &mut TestAppContext) -> [Surface; 4] {
        let handle = open_host(cx);
        cx.update(|cx| cx.set_reduce_motion(reduce_motion));
        cx.update_window(handle, |_, window, cx| {
            open(Confirmations::default(), window, cx)
        })
        .unwrap();
        let opening = surface(handle, cx);
        cx.executor().advance_clock(EARLY);
        let early = surface(handle, cx);
        cx.executor().advance_clock(SETTLED - EARLY);
        let settled = surface(handle, cx);
        cx.executor().advance_clock(LONG_AFTER);
        [opening, early, settled, surface(handle, cx)]
    }

    fn assert_fades_in_while_rising_into_place(open: Opener, cx: &mut TestAppContext) {
        let [opening, early, settled, long_after] = entrance(open, false, cx);
        let rise = settled.top - opening.top;

        assert!(rise >= px(6.) && rise <= px(8.), "rose {rise:?}");
        assert!(settled.top - early.top < px(2.), "{early:?} {settled:?}");
        assert!(!opening.shown);
        assert!(early.shown);
        assert_eq!(settled, long_after);
    }

    fn backdrop(handle: AnyWindowHandle, cx: &mut TestAppContext) -> Hsla {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            cx.theme().overlay
        })
        .unwrap()
    }

    fn resting_backdrop(cx: &mut TestAppContext) -> Hsla {
        cx.update(|cx| cx.theme().overlay)
    }

    fn backdrop_entrance(
        handle: AnyWindowHandle,
        open: impl FnOnce(&mut Window, &mut App),
        cx: &mut TestAppContext,
    ) -> [Hsla; 4] {
        cx.update_window(handle, |_, window, cx| open(window, cx))
            .unwrap();
        let opening = backdrop(handle, cx);
        cx.executor().advance_clock(EARLY);
        let early = backdrop(handle, cx);
        cx.executor().advance_clock(SETTLED - EARLY);
        let settled = backdrop(handle, cx);
        cx.executor().advance_clock(LONG_AFTER);
        [opening, early, settled, backdrop(handle, cx)]
    }

    fn open_settled(open: Opener, cx: &mut TestAppContext) -> AnyWindowHandle {
        let handle = open_host(cx);
        cx.update_window(handle, |_, window, cx| {
            open(Confirmations::default(), window, cx)
        })
        .unwrap();
        backdrop(handle, cx);
        cx.executor().advance_clock(LONG_AFTER);
        backdrop(handle, cx);
        handle
    }

    fn assert_backdrop_fades_in(open: Opener, cx: &mut TestAppContext) {
        let handle = open_host(cx);
        let resting = resting_backdrop(cx);
        let [opening, early, settled, long_after] = backdrop_entrance(
            handle,
            |window, cx| open(Confirmations::default(), window, cx),
            cx,
        );

        assert!(resting.a > 0.);
        assert!(opening.a < 0.01, "{opening:?}");
        assert!(early.a > 0. && early.a < resting.a, "{early:?} {resting:?}");
        assert_eq!(settled, resting);
        assert_eq!(long_after, resting);
    }

    async fn wait_for_dialog(handle: AnyWindowHandle, shown: bool, cx: &mut TestAppContext) {
        cx.wait_for(handle, Duration::from_secs(1), move |window, _| {
            window.try_find("dialog").is_some() == shown
        })
        .await;
    }

    async fn confirmations_after_enter(
        open: Opener,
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

    #[gpui_kit::test]
    fn dialogs_fade_in_while_rising_a_few_pixels_into_place(cx: &mut TestAppContext) {
        assert_fades_in_while_rising_into_place(open_dialog_with_close, cx);
    }

    #[gpui_kit::test]
    fn alerts_enter_like_every_other_dialog(cx: &mut TestAppContext) {
        assert_fades_in_while_rising_into_place(open_alert, cx);
    }

    #[gpui_kit::test]
    fn dialogs_open_in_place_when_the_system_reduces_motion(cx: &mut TestAppContext) {
        let [opening, early, settled, long_after] = entrance(open_dialog_with_close, true, cx);

        assert!(opening.shown);
        assert_eq!(opening, early);
        assert_eq!(opening, settled);
        assert_eq!(opening, long_after);
    }

    #[gpui_kit::test]
    fn the_backdrop_fades_in_with_the_first_dialog(cx: &mut TestAppContext) {
        assert_backdrop_fades_in(open_dialog_with_close, cx);
    }

    #[gpui_kit::test]
    fn the_backdrop_fades_in_with_the_first_alert(cx: &mut TestAppContext) {
        assert_backdrop_fades_in(open_alert, cx);
    }

    #[gpui_kit::test]
    fn a_nested_dialog_keeps_the_backdrop_dimmed(cx: &mut TestAppContext) {
        let handle = open_settled(open_dialog_with_close, cx);
        let resting = resting_backdrop(cx);

        let frames = backdrop_entrance(
            handle,
            |window, cx| open_alert(Confirmations::default(), window, cx),
            cx,
        );

        assert_eq!(frames, [resting; 4]);
    }

    #[gpui_kit::test]
    fn a_dialog_replacing_a_closing_one_keeps_the_backdrop_dimmed(cx: &mut TestAppContext) {
        let handle = open_settled(open_dialog_with_close, cx);
        let resting = resting_backdrop(cx);

        let frames = backdrop_entrance(
            handle,
            |window, cx| {
                window.close_dialog(cx);
                open_alert(Confirmations::default(), window, cx);
            },
            cx,
        );

        assert_eq!(frames, [resting; 4]);
    }

    #[gpui_kit::test]
    fn the_next_first_dialog_fades_the_backdrop_in_again(cx: &mut TestAppContext) {
        let handle = open_settled(open_dialog_with_close, cx);
        let resting = resting_backdrop(cx);
        cx.update_window(handle, |_, window, cx| window.close_dialog(cx))
            .unwrap();
        backdrop(handle, cx);
        cx.executor().advance_clock(LONG_AFTER);
        backdrop(handle, cx);

        let [opening, early, settled, _] = backdrop_entrance(
            handle,
            |window, cx| open_alert(Confirmations::default(), window, cx),
            cx,
        );

        assert!(opening.a < 0.01, "{opening:?}");
        assert!(early.a > 0. && early.a < resting.a, "{early:?} {resting:?}");
        assert_eq!(settled, resting);
    }

    #[gpui_kit::test]
    fn the_backdrop_dims_at_once_when_the_system_reduces_motion(cx: &mut TestAppContext) {
        let handle = open_host(cx);
        cx.update(|cx| cx.set_reduce_motion(true));
        let resting = resting_backdrop(cx);

        let frames = backdrop_entrance(
            handle,
            |window, cx| open_dialog_with_close(Confirmations::default(), window, cx),
            cx,
        );

        assert_eq!(frames, [resting; 4]);
    }

    #[gpui_kit::test]
    fn the_backdrop_settles_on_an_appearance_chosen_while_it_fades_in(cx: &mut TestAppContext) {
        let handle = open_host(cx);
        cx.update(|cx| theme::set_appearance(Appearance::Light, cx));
        let light = resting_backdrop(cx);
        cx.update(|cx| theme::set_appearance(Appearance::Dark, cx));
        let dark = resting_backdrop(cx);
        cx.update_window(handle, |_, window, cx| {
            open_dialog_with_close(Confirmations::default(), window, cx)
        })
        .unwrap();
        backdrop(handle, cx);
        cx.executor().advance_clock(EARLY);
        backdrop(handle, cx);
        cx.update(|cx| theme::set_appearance(Appearance::Light, cx));
        cx.executor().advance_clock(LONG_AFTER);

        assert_ne!(light, dark);
        assert_eq!(backdrop(handle, cx), light);
    }
}
