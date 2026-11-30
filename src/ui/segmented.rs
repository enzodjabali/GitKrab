use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable, h_flex};
use gpui_kit::{
    App, ClickEvent, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, px,
};

use crate::theme::Palette;

const SEGMENT_HEIGHT: f32 = 24.;

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

struct Segment {
    id: SharedString,
    icon: Option<IconName>,
    label: SharedString,
    selected: bool,
    on_click: ClickHandler,
}

#[derive(IntoElement, Default)]
pub struct SegmentedControl {
    segments: Vec<Segment>,
}

impl SegmentedControl {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn segment(
        mut self,
        id: &'static str,
        icon: IconName,
        label: &'static str,
        selected: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.segments.push(Segment {
            id: id.into(),
            icon: Some(icon),
            label: label.into(),
            selected,
            on_click: Rc::new(on_click),
        });
        self
    }

    pub fn segment_named(
        mut self,
        label: String,
        selected: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        let label: SharedString = label.into();
        self.segments.push(Segment {
            id: label.clone(),
            icon: None,
            label,
            selected,
            on_click: Rc::new(on_click),
        });
        self
    }
}

impl RenderOnce for SegmentedControl {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = Palette::of(cx);
        h_flex()
            .flex_shrink_0()
            .rounded_md()
            .border_1()
            .border_color(palette.raised)
            .overflow_hidden()
            .children(self.segments.into_iter().map(|segment| {
                let on_click = segment.on_click;
                let (background, color) = if segment.selected {
                    (palette.segment, palette.text_strong)
                } else {
                    (palette.panel_header, palette.text_muted)
                };
                h_flex()
                    .id(segment.id)
                    .h(px(SEGMENT_HEIGHT))
                    .px_2()
                    .gap_1()
                    .bg(background)
                    .text_sm()
                    .text_color(color)
                    .cursor_pointer()
                    .hover(|segment| segment.text_color(palette.text_strong))
                    .children(segment.icon.map(|icon| Icon::new(icon).xsmall()))
                    .child(segment.label)
                    .on_click(move |event, window, cx| on_click(event, window, cx))
            }))
    }
}
