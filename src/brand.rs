use std::sync::{Arc, OnceLock};

use gpui_kit::{Img, Pixels, RenderImage, Styled, Window, img};
use image::{Frame, ImageFormat, RgbaImage};

pub const APP_NAME: &str = "GitKrab";
pub const APP_ID: &str = "gitkrab";
pub const PUBLISHER: &str = "edj-labs";

struct Logo {
    pixels: f32,
    png: &'static [u8],
    image: OnceLock<Option<Arc<RenderImage>>>,
}

impl Logo {
    const fn new(pixels: f32, png: &'static [u8]) -> Self {
        Self {
            pixels,
            png,
            image: OnceLock::new(),
        }
    }

    fn decode(&self) -> Option<RgbaImage> {
        image::load_from_memory_with_format(self.png, ImageFormat::Png)
            .ok()
            .map(|logo| logo.into_rgba8())
    }

    fn image(&self) -> Option<Arc<RenderImage>> {
        self.image
            .get_or_init(|| {
                let mut pixels = self.decode()?;
                for pixel in pixels.as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
                Some(Arc::new(RenderImage::new(vec![Frame::new(pixels)])))
            })
            .clone()
    }
}

static LOGOS: [Logo; 3] = [
    Logo::new(64., include_bytes!("../assets/brand/mark/gitkrab-64.png")),
    Logo::new(128., include_bytes!("../assets/brand/mark/gitkrab-128.png")),
    Logo::new(256., include_bytes!("../assets/brand/mark/gitkrab-256.png")),
];
static WINDOW_ICON: Logo = Logo::new(128., include_bytes!("../assets/brand/gitkrab-128.png"));

fn logo_covering(pixels: f32) -> &'static Logo {
    LOGOS
        .iter()
        .find(|logo| logo.pixels >= pixels)
        .unwrap_or(&LOGOS[LOGOS.len() - 1])
}

pub fn logo(size: Pixels, window: &Window) -> Option<Img> {
    let image = logo_covering(f32::from(size) * window.scale_factor()).image()?;
    Some(img(image).size(size).flex_shrink_0())
}

pub fn window_icon() -> Option<Arc<RgbaImage>> {
    WINDOW_ICON.decode().map(Arc::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_smallest_logo_that_stays_sharp() {
        assert_eq!(logo_covering(48.).pixels, 64.);
        assert_eq!(logo_covering(64.).pixels, 64.);
        assert_eq!(logo_covering(96.).pixels, 128.);
        assert_eq!(logo_covering(192.).pixels, 256.);
        assert_eq!(logo_covering(600.).pixels, 256.);
    }

    #[test]
    fn every_logo_has_the_size_it_claims() {
        for logo in &LOGOS {
            let decoded = image::load_from_memory(logo.png).unwrap();
            assert_eq!(decoded.width() as f32, logo.pixels);
            assert_eq!(decoded.height() as f32, logo.pixels);
        }
        let icon = window_icon().unwrap();
        assert_eq!((icon.width(), icon.height()), (128, 128));
    }

    #[test]
    fn decodes_each_logo_once_with_the_channels_the_renderer_reads() {
        for logo in &LOGOS {
            let image = logo.image().unwrap();
            assert!(Arc::ptr_eq(&image, &logo.image().unwrap()));
            let decoded = logo.decode().unwrap();
            let shown = image.as_bytes(0).unwrap();
            assert_eq!(shown.len(), decoded.as_raw().len());
            for (shown, [red, green, blue, alpha]) in shown
                .as_chunks::<4>()
                .0
                .iter()
                .zip(decoded.pixels().map(|pixel| pixel.0))
            {
                assert_eq!(*shown, [blue, green, red, alpha]);
            }
        }
    }
}
