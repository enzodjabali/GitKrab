use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, mpsc};

use gpui_kit::RenderImage;
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::page::Page;
use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use image::{Frame, RgbaImage};

const RENDERER_THREAD: &str = "pdf-pages";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageSize {
    pub width: f32,
    pub height: f32,
}

pub struct Document {
    pub bytes: Arc<Vec<u8>>,
    pub pages: Vec<PageSize>,
    pub page_count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PageRequest {
    pub index: usize,
    pub width: u32,
}

pub enum PageResult {
    Rendered {
        index: usize,
        width: u32,
        image: Arc<RenderImage>,
    },
    Failed {
        index: usize,
    },
}

impl Document {
    pub fn read(bytes: Vec<u8>, page_limit: usize) -> Result<Self, String> {
        let bytes = Arc::new(bytes);
        let pdf = Pdf::new(bytes.clone()).map_err(|error| {
            match error {
                LoadPdfError::Decryption(DecryptionError::PasswordProtected) => {
                    "This PDF is protected by a password, so it cannot be shown here"
                }
                LoadPdfError::Decryption(_) => {
                    "This PDF is encrypted in a way that cannot be read here"
                }
                LoadPdfError::Invalid => "This PDF could not be read",
            }
            .to_string()
        })?;
        let pages = pdf.pages();
        if pages.is_empty() {
            return Err("This PDF has no pages".to_string());
        }
        Ok(Self {
            pages: pages
                .iter()
                .take(page_limit)
                .map(|page| {
                    let (width, height) = page.render_dimensions();
                    PageSize {
                        width: width.max(1.),
                        height: height.max(1.),
                    }
                })
                .collect(),
            page_count: pages.len(),
            bytes,
        })
    }

    pub fn is_truncated(&self) -> bool {
        self.pages.len() < self.page_count
    }
}

enum RendererMessage {
    Show(Vec<PageRequest>),
    Forget(Vec<usize>),
}

pub struct PageRenderer {
    messages: mpsc::Sender<RendererMessage>,
}

impl PageRenderer {
    pub fn start(bytes: Arc<Vec<u8>>, results: async_channel::Sender<PageResult>) -> Self {
        let (messages, received) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name(RENDERER_THREAD.to_string())
            .spawn(move || render_requested_pages(bytes, received, results));
        drop(spawned);
        Self { messages }
    }

    pub fn request(&self, pages: Vec<PageRequest>) {
        self.messages.send(RendererMessage::Show(pages)).ok();
    }

    pub fn forget(&self, pages: Vec<usize>) {
        if !pages.is_empty() {
            self.messages.send(RendererMessage::Forget(pages)).ok();
        }
    }
}

#[derive(Default)]
struct PageQueue {
    waiting: VecDeque<PageRequest>,
    delivered: HashSet<PageRequest>,
}

impl PageQueue {
    fn receive(&mut self, message: RendererMessage) {
        match message {
            RendererMessage::Show(requested) => {
                self.waiting = requested
                    .into_iter()
                    .filter(|request| !self.delivered.contains(request))
                    .collect();
            }
            RendererMessage::Forget(pages) => {
                self.delivered
                    .retain(|request| !pages.contains(&request.index));
            }
        }
    }

    fn next(&mut self) -> Option<PageRequest> {
        let request = self.waiting.pop_front()?;
        self.delivered.insert(request);
        Some(request)
    }
}

fn render_requested_pages(
    bytes: Arc<Vec<u8>>,
    received: mpsc::Receiver<RendererMessage>,
    results: async_channel::Sender<PageResult>,
) {
    let Ok(pdf) = Pdf::new(bytes) else {
        return;
    };
    let pages = pdf.pages();
    let cache = RenderCache::new();
    let settings = InterpreterSettings::default();
    let mut queue = PageQueue::default();
    loop {
        if queue.waiting.is_empty() {
            match received.recv() {
                Ok(message) => queue.receive(message),
                Err(_) => return,
            }
        }
        while let Ok(message) = received.try_recv() {
            queue.receive(message);
        }
        let Some(request) = queue.next() else {
            continue;
        };
        let result = match pages
            .get(request.index)
            .and_then(|page| render_page(page, &cache, &settings, request.width))
        {
            Some(image) => PageResult::Rendered {
                index: request.index,
                width: request.width,
                image,
            },
            None => PageResult::Failed {
                index: request.index,
            },
        };
        if results.send_blocking(result).is_err() {
            return;
        }
    }
}

fn render_page<'a>(
    page: &'a Page<'a>,
    cache: &RenderCache<'a>,
    settings: &InterpreterSettings,
    width: u32,
) -> Option<Arc<RenderImage>> {
    let (page_width, _) = page.render_dimensions();
    let scale = width as f32 / page_width.max(1.);
    let pixmap = hayro::render(
        page,
        cache,
        settings,
        &RenderSettings::default(),
        &PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        },
    );
    let (pixel_width, pixel_height) = (u32::from(pixmap.width()), u32::from(pixmap.height()));
    let mut pixels = pixmap.data_as_u8_slice().to_vec();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let pixels = RgbaImage::from_raw(pixel_width, pixel_height, pixels)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(pixels)])))
}

#[cfg(test)]
pub mod sample {
    pub fn document(pages: usize) -> Vec<u8> {
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            String::new(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        ];
        let mut kids = Vec::new();
        for number in 1..=pages {
            let content = format!(
                "0.2 0.4 0.8 rg 72 400 468 220 re f BT /F1 24 Tf 72 700 Td (Page {number}) Tj ET"
            );
            objects.push(format!(
                "<< /Length {} >>\nstream\n{content}\nendstream",
                content.len()
            ));
            let content_id = objects.len();
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {content_id} 0 R /Resources << /Font << /F1 3 0 R >> >> >>"
            ));
            kids.push(format!("{} 0 R", objects.len()));
        }
        objects[1] = format!(
            "<< /Type /Pages /Kids [{}] /Count {pages} >>",
            kids.join(" ")
        );
        let mut out = String::from("%PDF-1.4\n");
        let mut offsets = Vec::new();
        for (index, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.push_str(&format!("{} 0 obj\n{body}\nendobj\n", index + 1));
        }
        let table = out.len();
        out.push_str(&format!(
            "xref\n0 {}\n0000000000 65535 f \n",
            objects.len() + 1
        ));
        for offset in offsets {
            out.push_str(&format!("{offset:010} 00000 n \n"));
        }
        out.push_str(&format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n",
            objects.len() + 1
        ));
        out.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    const LETTER: PageSize = PageSize {
        width: 612.,
        height: 792.,
    };

    fn next_result(results: &async_channel::Receiver<PageResult>) -> PageResult {
        let started = Instant::now();
        loop {
            if let Ok(result) = results.try_recv() {
                return result;
            }
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "no page was rendered"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn reads_the_size_of_every_page() {
        let document = Document::read(sample::document(3), 1000).unwrap();

        assert_eq!(document.page_count, 3);
        assert_eq!(document.pages, vec![LETTER; 3]);
        assert!(!document.is_truncated());
    }

    #[test]
    fn keeps_only_the_first_pages_of_a_long_document() {
        let document = Document::read(sample::document(5), 2).unwrap();

        assert_eq!(document.page_count, 5);
        assert_eq!(document.pages.len(), 2);
        assert!(document.is_truncated());
    }

    #[test]
    fn refuses_a_file_that_is_not_a_pdf() {
        assert!(Document::read(b"%PDF-1.4\nnot really a document".to_vec(), 1000).is_err());
        assert!(Document::read(Vec::new(), 1000).is_err());
    }

    #[test]
    fn draws_a_page_once_until_the_view_forgets_it() {
        let page = |index| PageRequest { index, width: 512 };
        let mut queue = PageQueue::default();

        queue.receive(RendererMessage::Show(vec![page(0), page(1)]));
        assert_eq!(queue.next(), Some(page(0)));
        queue.receive(RendererMessage::Show(vec![page(0), page(1), page(2)]));
        assert_eq!(queue.next(), Some(page(1)));
        assert_eq!(queue.next(), Some(page(2)));
        assert_eq!(queue.next(), None);

        queue.receive(RendererMessage::Forget(vec![0]));
        queue.receive(RendererMessage::Show(vec![page(0), page(1)]));
        assert_eq!(queue.next(), Some(page(0)));
        assert_eq!(queue.next(), None);
        queue.receive(RendererMessage::Show(vec![PageRequest {
            index: 1,
            width: 1024,
        }]));
        assert_eq!(queue.next().map(|request| request.width), Some(1024));
    }

    #[test]
    fn renders_the_requested_pages_on_its_own_thread() {
        let (sender, results) = async_channel::unbounded();
        let renderer = PageRenderer::start(Arc::new(sample::document(2)), sender);

        renderer.request(vec![
            PageRequest {
                index: 1,
                width: 256,
            },
            PageRequest {
                index: 7,
                width: 256,
            },
        ]);

        let PageResult::Rendered {
            index,
            width,
            image,
        } = next_result(&results)
        else {
            panic!("the page is rendered");
        };
        assert_eq!((index, width), (1, 256));
        let size = image.size(0);
        assert_eq!((size.width.0, size.height.0), (256, 331));
        let pixels = image.as_bytes(0).unwrap();
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel != &[255; 4])
        );
        assert!(matches!(
            next_result(&results),
            PageResult::Failed { index: 7 }
        ));
    }
}
