use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::{Sizable, Size};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, Easing, IntoElement, ParentElement, RenderOnce, SharedString, Styled, TimedTransformation,
    Transformation, Window, div, svg,
};

const TURN: Duration = Duration::from_millis(800);

#[derive(IntoElement)]
pub struct Spinner {
    size: Size,
}

impl Spinner {
    pub fn new() -> Self {
        Self { size: Size::Small }
    }
}

impl Default for Spinner {
    fn default() -> Self {
        Self::new()
    }
}

impl Sizable for Spinner {
    fn with_size(mut self, size: impl Into<Size>) -> Self {
        self.size = size.into();
        self
    }
}

impl RenderOnce for Spinner {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div().child(
            svg()
                .path(IconName::Loader.path())
                .flex_shrink_0()
                .map(|icon| match self.size {
                    Size::Size(side) => icon.size(side),
                    Size::XSmall => icon.size_3(),
                    Size::Small => icon.size_3p5(),
                    Size::Medium => icon.size_4(),
                    Size::Large => icon.size_6(),
                })
                .text_color(window.text_style().color)
                .with_timed_transformation(
                    TimedTransformation::rotation(TURN, Transformation::default())
                        .with_easing(Easing::EaseInOut),
                ),
        )
    }
}

pub trait SpinnerLabel {
    fn label_spinning(
        self,
        label: impl Into<SharedString>,
        spinning: bool,
        size: impl Into<Size>,
    ) -> Self;
}

impl SpinnerLabel for Button {
    fn label_spinning(
        self,
        label: impl Into<SharedString>,
        spinning: bool,
        size: impl Into<Size>,
    ) -> Self {
        let label = label.into();
        if !spinning {
            return self.label(label);
        }
        self.accessibility_label(label.clone())
            .child(Spinner::new().with_size(size))
            .child(
                div()
                    .min_w_0()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(label),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::time::Duration;

    use gpui_kit::assets::{AllAssets, IconName};
    use gpui_kit::component::button::{Button, ButtonVariants};
    use gpui_kit::component::{Sizable, Size};
    use gpui_kit::{
        AnyElement, AnyWindowHandle, AppContext, AssetSource, Bounds, Context, IntoElement,
        ParentElement, Pixels, Render, Styled, TestAppContext, Window, div, px,
    };

    use super::{Spinner, SpinnerLabel};

    struct Host {
        content: fn() -> AnyElement,
        renders: Rc<Cell<usize>>,
        spinner_bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.renders.set(self.renders.get() + 1);
            let spinner_bounds = self.spinner_bounds.clone();
            div().flex().child(
                div()
                    .flex()
                    .items_start()
                    .on_children_prepainted(move |bounds, _, _| {
                        *spinner_bounds.borrow_mut() = bounds;
                    })
                    .child((self.content)()),
            )
        }
    }

    struct OpenHost {
        handle: AnyWindowHandle,
        renders: Rc<Cell<usize>>,
        spinner_bounds: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    }

    fn open_host(content: fn() -> AnyElement, cx: &mut TestAppContext) -> OpenHost {
        cx.update(gpui_kit::init);
        let renders = Rc::new(Cell::new(0));
        let spinner_bounds = Rc::new(RefCell::new(Vec::new()));
        let window = cx.add_window({
            let renders = renders.clone();
            let spinner_bounds = spinner_bounds.clone();
            move |_, _| Host {
                content,
                renders,
                spinner_bounds,
            }
        });
        cx.run_until_parked();
        OpenHost {
            handle: window.into(),
            renders,
            spinner_bounds,
        }
    }

    fn frames_requested_over_a_second(handle: AnyWindowHandle, cx: &mut TestAppContext) -> usize {
        (0..10)
            .map(|_| {
                cx.executor().advance_clock(Duration::from_millis(100));
                let requested = cx
                    .update_window(handle, |_, window, cx| window.simulate_next_frame(cx))
                    .unwrap();
                cx.run_until_parked();
                requested
            })
            .sum()
    }

    fn assert_shown_without_frames_or_renders(
        content: fn() -> AnyElement,
        cx: &mut TestAppContext,
    ) {
        let host = open_host(content, cx);
        let renders_before = host.renders.get();

        assert_eq!(frames_requested_over_a_second(host.handle, cx), 0);
        assert_eq!(host.renders.get(), renders_before);
    }

    fn spinner_side(content: fn() -> AnyElement, cx: &mut TestAppContext) -> Pixels {
        let host = open_host(content, cx);
        let bounds = host.spinner_bounds.borrow();
        assert_eq!(bounds.len(), 1);
        assert_eq!(bounds[0].size.width, bounds[0].size.height);
        bounds[0].size.width
    }

    #[gpui_kit::test]
    fn a_spinner_asks_for_no_frames_and_no_renders_of_its_view(cx: &mut TestAppContext) {
        assert_shown_without_frames_or_renders(|| Spinner::new().into_any_element(), cx);
    }

    #[gpui_kit::test]
    fn a_spinning_button_asks_for_no_frames_and_no_renders_of_its_view(cx: &mut TestAppContext) {
        assert_shown_without_frames_or_renders(
            || {
                Button::new("commit")
                    .primary()
                    .label_spinning("Commit", true, Size::Medium)
                    .into_any_element()
            },
            cx,
        );
    }

    #[gpui_kit::test]
    fn a_spinner_is_as_large_as_a_small_icon(cx: &mut TestAppContext) {
        assert_eq!(
            spinner_side(|| Spinner::new().into_any_element(), cx),
            px(14.)
        );
    }

    #[gpui_kit::test]
    fn a_medium_spinner_is_as_large_as_a_medium_icon(cx: &mut TestAppContext) {
        assert_eq!(
            spinner_side(
                || Spinner::new().with_size(Size::Medium).into_any_element(),
                cx
            ),
            px(16.)
        );
    }

    #[test]
    fn the_spinner_icon_is_bundled_with_the_app() {
        let icon = AllAssets
            .load(IconName::Loader.path().as_ref())
            .unwrap()
            .expect("the loader icon is part of the app assets");
        assert!(String::from_utf8_lossy(&icon).contains("<svg"));
    }
}
