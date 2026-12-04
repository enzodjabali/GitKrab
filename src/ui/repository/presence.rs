use gpui_kit::base::{MotionStatus, MotionValue, Transition, TransitionState};
use gpui_kit::component::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{App, Div, InteractiveElement, ParentElement, Rems, Styled, Window, div, px};

pub const BANNER_HEIGHT: f32 = 40.;

pub struct Presented<T> {
    content: Option<T>,
    visibility: TransitionState<f32>,
}

impl<T> Default for Presented<T> {
    fn default() -> Self {
        Self {
            content: None,
            visibility: TransitionState::default(),
        }
    }
}

impl<T> Presented<T> {
    pub fn sample(
        &mut self,
        current: Option<T>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<(&T, Appearance)> {
        let present = self.hold(current);
        self.animate(present, window, cx)
    }

    pub fn hold_changes(&mut self, current: Option<&T>) -> bool
    where
        T: Clone + PartialEq,
    {
        if let Some(current) = current
            && self.content.as_ref() != Some(current)
        {
            self.content = Some(current.clone());
        }
        current.is_some()
    }

    pub fn animate(
        &mut self,
        present: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<(&T, Appearance)> {
        let transition = transition_towards(present, cx);
        let visibility = self
            .visibility
            .sample(target(present), transition, window, cx);
        self.follow(present, visibility)
    }

    #[cfg(test)]
    pub fn shown(&self) -> Option<&T> {
        self.content.as_ref()
    }

    fn hold(&mut self, current: Option<T>) -> bool {
        let present = current.is_some();
        if present {
            self.content = current;
        }
        present
    }

    fn follow(&mut self, present: bool, visibility: MotionValue<f32>) -> Option<(&T, Appearance)> {
        let settled = matches!(
            visibility.status,
            MotionStatus::Idle | MotionStatus::Finished
        );
        if !present && settled {
            self.content = None;
        }
        let appearance = Appearance {
            visibility: if settled {
                target(present)
            } else {
                visibility.value.clamp(0., 1.)
            },
            leaving: !present,
        };
        self.content.as_ref().map(|content| (content, appearance))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Appearance {
    pub visibility: f32,
    pub leaving: bool,
}

impl Appearance {
    pub fn reveal(self, height: f32, element: Div) -> Div {
        let hidden = 1. - self.visibility;
        div()
            .flex_shrink_0()
            .h(px(height * self.visibility))
            .overflow_hidden()
            .child(
                self.inert(element)
                    .top(px(-height * hidden))
                    .opacity(self.visibility),
            )
    }

    pub fn drop_in(self, mut element: Div, distance: Rems) -> Div {
        let shadow_ink = self.visibility.powi(3);
        for shadow in element.style().box_shadow.iter_mut().flatten() {
            shadow.color = shadow.color.opacity(shadow_ink);
        }
        self.inert(element)
            .top(-(distance * (1. - self.visibility)))
            .opacity(self.visibility)
    }

    fn inert(self, element: Div) -> Div {
        element.relative().when(self.leaving, |element| {
            element.child(div().absolute().inset_0().block_mouse_except_scroll())
        })
    }
}

fn target(present: bool) -> f32 {
    if present { 1. } else { 0. }
}

fn transition_towards(present: bool, cx: &App) -> Transition {
    let motion = cx.theme().motion_tokens();
    if present {
        Transition::new(motion.duration_normal).easing(motion.easing_enter.clone())
    } else {
        Transition::new(motion.duration_fast).easing(motion.easing_exit.clone())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use gpui_kit::component::button::Button;
    use gpui_kit::component::h_flex;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        AnyWindowHandle, AppContext, Context, Entity, IntoElement, Render, TestAppContext,
        WindowOptions,
    };

    use super::*;
    use crate::settings::{Settings, SettingsStore};
    use crate::{theme, ui};

    fn value(value: f32, status: MotionStatus) -> MotionValue<f32> {
        MotionValue { value, status }
    }

    fn shown(
        presented: &mut Presented<&'static str>,
        current: Option<&'static str>,
        visibility: MotionValue<f32>,
    ) -> Option<(&'static str, Appearance)> {
        let present = presented.hold(current);
        presented
            .follow(present, visibility)
            .map(|(content, appearance)| (*content, appearance))
    }

    #[test]
    fn an_element_that_goes_away_keeps_its_last_content_until_its_exit_ends() {
        let mut presented = Presented::default();

        assert_eq!(
            shown(&mut presented, None, value(0., MotionStatus::Idle)),
            None
        );
        assert_eq!(
            shown(
                &mut presented,
                Some("rejected"),
                value(0.25, MotionStatus::Running)
            ),
            Some((
                "rejected",
                Appearance {
                    visibility: 0.25,
                    leaving: false
                }
            ))
        );
        assert_eq!(
            shown(&mut presented, None, value(0.6, MotionStatus::Running)),
            Some((
                "rejected",
                Appearance {
                    visibility: 0.6,
                    leaving: true
                }
            ))
        );
        assert_eq!(
            shown(&mut presented, None, value(0., MotionStatus::Finished)),
            None
        );
        assert_eq!(
            shown(&mut presented, None, value(0., MotionStatus::Idle)),
            None
        );
    }

    #[test]
    fn an_element_coming_back_during_its_exit_shows_its_new_content() {
        let mut presented = Presented::default();
        shown(&mut presented, Some("first"), value(1., MotionStatus::Idle));
        shown(&mut presented, None, value(0.4, MotionStatus::Running));

        assert_eq!(
            shown(
                &mut presented,
                Some("second"),
                value(0.4, MotionStatus::Running)
            ),
            Some((
                "second",
                Appearance {
                    visibility: 0.4,
                    leaving: false
                }
            ))
        );
    }

    #[test]
    fn an_unchanged_content_is_kept_without_being_copied_again() {
        let mut presented: Presented<Rc<str>> = Presented::default();
        let first: Rc<str> = Rc::from("rejected");
        let same: Rc<str> = Rc::from("rejected");
        let other: Rc<str> = Rc::from("diverged");

        assert!(presented.hold_changes(Some(&first)));
        assert!(presented.hold_changes(Some(&same)));
        assert!(
            presented
                .shown()
                .is_some_and(|shown| Rc::ptr_eq(shown, &first))
        );

        assert!(presented.hold_changes(Some(&other)));
        assert!(
            presented
                .shown()
                .is_some_and(|shown| Rc::ptr_eq(shown, &other))
        );

        assert!(!presented.hold_changes(None));
        assert!(
            presented
                .shown()
                .is_some_and(|shown| Rc::ptr_eq(shown, &other))
        );
    }

    struct Harness {
        current: Option<&'static str>,
        presented: Presented<&'static str>,
        last: Option<(&'static str, Appearance)>,
        presses: Rc<Cell<usize>>,
    }

    impl Render for Harness {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.last = self
                .presented
                .sample(self.current, window, cx)
                .map(|(content, appearance)| (*content, appearance));
            let presses = self.presses.clone();
            div().size_full().children(self.last.map(|(_, appearance)| {
                appearance.reveal(
                    BANNER_HEIGHT,
                    h_flex().h(px(BANNER_HEIGHT)).child(
                        Button::new("banner-button")
                            .label("Press")
                            .on_click(move |_, _, _| presses.set(presses.get() + 1)),
                    ),
                )
            }))
        }
    }

    fn open(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Harness>) {
        let (handle, harness) = cx.update(|cx| {
            ui::init(cx);
            theme::init(cx);
            SettingsStore::keep_in_memory(Settings::default(), cx);
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| Harness {
                    current: None,
                    presented: Presented::default(),
                    last: None,
                    presses: Rc::default(),
                })
            })
            .unwrap()
        });
        draw(handle, cx);
        (handle, harness)
    }

    fn draw(handle: AnyWindowHandle, cx: &mut TestAppContext) {
        cx.update_window(handle, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
    }

    fn wait(milliseconds: u64, handle: AnyWindowHandle, cx: &mut TestAppContext) {
        cx.executor()
            .advance_clock(Duration::from_millis(milliseconds));
        draw(handle, cx);
    }

    fn set(harness: &Entity<Harness>, current: Option<&'static str>, cx: &mut TestAppContext) {
        harness.update(cx, |harness, cx| {
            harness.current = current;
            cx.notify();
        });
    }

    fn last(harness: &Entity<Harness>, cx: &TestAppContext) -> Option<(&'static str, Appearance)> {
        cx.read(|cx| harness.read(cx).last)
    }

    fn visibility(harness: &Entity<Harness>, cx: &TestAppContext) -> Option<f32> {
        last(harness, cx).map(|(_, appearance)| appearance.visibility)
    }

    #[gpui_kit::test]
    fn an_element_fades_in_and_out_with_a_shorter_exit(cx: &mut TestAppContext) {
        let (handle, harness) = open(cx);
        assert_eq!(last(&harness, cx), None);

        set(&harness, Some("banner"), cx);
        draw(handle, cx);
        assert_eq!(visibility(&harness, cx), Some(0.));
        wait(90, handle, cx);
        assert!(visibility(&harness, cx).is_some_and(|shown| shown > 0. && shown < 1.));
        wait(100, handle, cx);
        assert_eq!(visibility(&harness, cx), Some(1.));

        set(&harness, None, cx);
        draw(handle, cx);
        assert!(last(&harness, cx).is_some_and(|(_, appearance)| appearance.leaving));
        wait(60, handle, cx);
        let leaving = last(&harness, cx).unwrap();
        assert_eq!(leaving.0, "banner");
        assert!(leaving.1.leaving);
        assert!(leaving.1.visibility > 0. && leaving.1.visibility < 1.);
        wait(70, handle, cx);
        assert_eq!(last(&harness, cx), None);
    }

    #[gpui_kit::test]
    fn an_element_appears_and_goes_at_once_when_motion_is_reduced(cx: &mut TestAppContext) {
        let (handle, harness) = open(cx);
        cx.update(|cx| cx.set_reduce_motion(true));

        set(&harness, Some("banner"), cx);
        draw(handle, cx);
        assert_eq!(visibility(&harness, cx), Some(1.));

        set(&harness, None, cx);
        draw(handle, cx);
        assert_eq!(last(&harness, cx), None);
    }

    fn press(handle: AnyWindowHandle, harness: &Entity<Harness>, cx: &mut TestAppContext) -> usize {
        cx.update_window(handle, |_, window, cx| window.click("banner-button", cx))
            .unwrap();
        cx.read(|cx| harness.read(cx).presses.get())
    }

    #[gpui_kit::test]
    fn a_leaving_element_stays_drawn_but_ignores_the_pointer(cx: &mut TestAppContext) {
        let (handle, harness) = open(cx);
        set(&harness, Some("banner"), cx);
        draw(handle, cx);
        wait(200, handle, cx);
        assert_eq!(press(handle, &harness, cx), 1);

        set(&harness, None, cx);
        draw(handle, cx);
        wait(20, handle, cx);
        assert!(visibility(&harness, cx).is_some_and(|shown| shown > 0.5 && shown < 1.));
        assert_eq!(press(handle, &harness, cx), 1);

        wait(150, handle, cx);
        let drawn = cx
            .update_window(handle, |_, window, _| {
                window.try_find("banner-button").is_some()
            })
            .unwrap();
        assert!(!drawn);
    }
}
