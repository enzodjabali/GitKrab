use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Sizable, h_flex};
use gpui_kit::{
    AnyElement, Context, IntoElement, ListAlignment, ListState, ParentElement, Pixels, Render,
    RenderImage, Styled, Subscription, Task, Window, canvas, div, img, list, px, white,
};

use crate::pdf::{Document, PageRenderer, PageRequest, PageResult, PageSize};
use crate::theme::Palette;

const PAGE_GAP: f32 = 16.;
const LIST_OVERDRAW: f32 = 600.;
const PIXELS_PER_POINT: f32 = 96. / 72.;
const LARGEST_ZOOM: f32 = 2.;
const PIXEL_WIDTH_STEP: u32 = 256;
const LARGEST_PIXEL_WIDTH: u32 = 2048;
const LARGEST_PIXEL_HEIGHT: u32 = 4096;
const PAGES_KEPT_AROUND: usize = 1;

#[derive(Default)]
struct PageState {
    image: Option<(u32, Arc<RenderImage>)>,
    requested: Option<u32>,
    failed: bool,
}

pub struct PdfView {
    document: Arc<Document>,
    list: ListState,
    list_width: Rc<Cell<Pixels>>,
    pages: Vec<PageState>,
    renderer: PageRenderer,
    seen: Vec<(usize, u32)>,
    flush_scheduled: bool,
    _results: Task<()>,
    _release: Subscription,
}

impl PdfView {
    pub fn new(document: Arc<Document>, cx: &mut Context<Self>) -> Self {
        let (sender, receiver) = async_channel::unbounded();
        let renderer = PageRenderer::start(document.bytes.clone(), sender);
        let results = cx.spawn(async move |view, cx| {
            while let Ok(result) = receiver.recv().await {
                if view.update(cx, |view, cx| view.accept(result, cx)).is_err() {
                    break;
                }
            }
        });
        let release = cx.on_release(|view: &mut Self, cx| {
            for page in &mut view.pages {
                if let Some((_, image)) = page.image.take() {
                    cx.drop_image(image, None);
                }
            }
        });
        let rows = document.pages.len() + usize::from(document.is_truncated());
        Self {
            list: ListState::new(rows, ListAlignment::Top, px(LIST_OVERDRAW)),
            list_width: Rc::new(Cell::new(px(0.))),
            pages: document
                .pages
                .iter()
                .map(|_| PageState::default())
                .collect(),
            document,
            renderer,
            seen: Vec::new(),
            flush_scheduled: false,
            _results: results,
            _release: release,
        }
    }

    fn accept(&mut self, result: PageResult, cx: &mut Context<Self>) {
        let (index, rendered) = match result {
            PageResult::Rendered {
                index,
                width,
                image,
            } => (index, Some((width, image))),
            PageResult::Failed { index } => (index, None),
        };
        let near = self.is_near_seen(index);
        let Some(page) = self.pages.get_mut(index) else {
            return;
        };
        match rendered {
            Some((width, image)) => {
                if page.requested.is_some_and(|requested| requested <= width) {
                    page.requested = None;
                }
                let sharper = page.image.as_ref().is_none_or(|(shown, _)| *shown < width);
                if near && sharper {
                    if let Some((_, previous)) = page.image.replace((width, image)) {
                        cx.drop_image(previous, None);
                    }
                } else if page.image.is_none() {
                    self.renderer.forget(vec![index]);
                }
            }
            None => {
                page.requested = None;
                page.failed = true;
            }
        }
        cx.notify();
    }

    fn is_near_seen(&self, index: usize) -> bool {
        let first = self.seen.iter().map(|(index, _)| *index).min();
        let last = self.seen.iter().map(|(index, _)| *index).max();
        match (first, last) {
            (Some(first), Some(last)) => {
                index + PAGES_KEPT_AROUND >= first && index <= last + PAGES_KEPT_AROUND
            }
            _ => false,
        }
    }

    fn flush(&mut self, window: &mut Window) {
        self.flush_scheduled = false;
        let mut evicted = Vec::new();
        for index in 0..self.pages.len() {
            if !self.is_near_seen(index)
                && let Some((_, image)) = self.pages[index].image.take()
            {
                window.drop_image(image).ok();
                evicted.push(index);
            }
        }
        self.renderer.forget(evicted);
        let mut wanted: Vec<PageRequest> = Vec::new();
        for (index, width) in &self.seen {
            let page = &self.pages[*index];
            let sharp = page.image.as_ref().is_some_and(|(shown, _)| shown >= width);
            if !sharp && !page.failed && !wanted.iter().any(|request| request.index == *index) {
                wanted.push(PageRequest {
                    index: *index,
                    width: *width,
                });
            }
        }
        wanted.sort_by_key(|request| request.index);
        let pending =
            self.pages.iter().enumerate().filter_map(|(index, page)| {
                page.requested.map(|width| PageRequest { index, width })
            });
        if pending.eq(wanted.iter().copied()) {
            return;
        }
        for page in &mut self.pages {
            page.requested = None;
        }
        for request in &wanted {
            self.pages[request.index].requested = Some(request.width);
        }
        self.renderer.request(wanted);
    }

    fn render_row(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::of(cx);
        let Some(size) = self.document.pages.get(index).copied() else {
            return div()
                .w_full()
                .p(px(PAGE_GAP))
                .text_sm()
                .text_color(palette.text_muted)
                .text_center()
                .child(format!(
                    "Only the first {} of {} pages are shown. Open the document to read the others.",
                    self.document.pages.len(),
                    self.document.page_count
                ))
                .into_any_element();
        };
        let largest = px(size.width * PIXELS_PER_POINT * LARGEST_ZOOM);
        let available = self.list_width.get() - px(PAGE_GAP * 2.);
        if available > px(0.) {
            let shown = available.min(largest);
            self.seen
                .push((index, pixel_width(shown, window.scale_factor(), size)));
            if !self.flush_scheduled {
                self.flush_scheduled = true;
                cx.defer_in(window, |view, window, _| view.flush(window));
            }
        } else {
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        let page = &self.pages[index];
        let content = match (&page.image, page.failed) {
            (Some((_, image)), _) => img(image.clone()).size_full().into_any_element(),
            (None, true) => h_flex()
                .size_full()
                .justify_center()
                .text_sm()
                .text_color(palette.danger)
                .child("This page could not be drawn")
                .into_any_element(),
            (None, false) => h_flex()
                .size_full()
                .justify_center()
                .child(Spinner::new().small())
                .into_any_element(),
        };
        div()
            .w_full()
            .px(px(PAGE_GAP))
            .pt(px(PAGE_GAP))
            .flex()
            .justify_center()
            .child(
                div()
                    .w_full()
                    .max_w(largest)
                    .aspect_ratio(size.width / size.height)
                    .bg(white())
                    .shadow_md()
                    .child(content),
            )
            .into_any_element()
    }
}

fn pixel_width(shown: Pixels, scale_factor: f32, size: PageSize) -> u32 {
    let wanted = (f32::from(shown) * scale_factor).ceil().max(1.) as u32;
    let stepped = wanted.div_ceil(PIXEL_WIDTH_STEP) * PIXEL_WIDTH_STEP;
    let tallest = (LARGEST_PIXEL_HEIGHT as f32 * size.width / size.height).floor() as u32;
    stepped.min(LARGEST_PIXEL_WIDTH).min(tallest.max(1))
}

impl Render for PdfView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.seen.clear();
        let palette = Palette::of(cx);
        let list_width = self.list_width.clone();
        div()
            .relative()
            .size_full()
            .bg(palette.panel)
            .child(
                canvas(
                    move |bounds, _, _| list_width.set(bounds.size.width),
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(
                list(self.list.clone(), cx.processor(Self::render_row))
                    .size_full()
                    .pb(px(PAGE_GAP)),
            )
            .vertical_scrollbar(&self.list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LETTER: PageSize = PageSize {
        width: 612.,
        height: 792.,
    };

    #[test]
    fn renders_pages_a_little_wider_than_shown_to_stay_sharp() {
        assert_eq!(pixel_width(px(900.), 1., LETTER), 1024);
        assert_eq!(pixel_width(px(1024.), 1., LETTER), 1024);
        assert_eq!(pixel_width(px(900.), 2., LETTER), 2048);
        assert_eq!(pixel_width(px(10.), 1., LETTER), 256);
    }

    #[test]
    fn caps_the_size_of_a_rendered_page() {
        let strip = PageSize {
            width: 100.,
            height: 2000.,
        };

        assert_eq!(pixel_width(px(3000.), 2., LETTER), LARGEST_PIXEL_WIDTH);
        assert_eq!(pixel_width(px(900.), 1., strip), 204);
    }
}
